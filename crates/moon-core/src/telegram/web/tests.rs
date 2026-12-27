//! HTTP regressions for Mini App cancel and panic writes.
//!
//! The oracle is Telegram's documented initData contract plus the write-route
//! limits: a launch older than one hour is not a credential, a body field the
//! route does not name is not a command, and a market longer than 64 bytes is
//! not sent. Status codes come from those rules, not from a value this module
//! computed and then read back.

use std::io::Read;
use std::sync::{Arc, RwLock, atomic::AtomicBool};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sha2::Sha256;
use touche::body::HttpBody;
use touche::{Body, Method, Request, StatusCode};

use super::dto::{StrategyDto, id_text};
use super::{
    Admission, App, CancelOrderBody, MiniAppApiError, MiniAppApiRequest, StrategyToggleBody,
};
use crate::config::Secret;

pub(super) const BOT_TOKEN: &str = "123456:authoring-fixture-token";
pub(super) const PAIRED_USER: i64 = 41;
/// Documented Mini App launch window. One second past this is not a credential.
const INIT_DATA_MAX_AGE_SECS: u64 = 3600;
const MAX_MARKET_BYTES: usize = 64;

/// Signs a percent-safe initData fixture with Telegram's two-stage HMAC-SHA256.
///
/// Args:
///     fields: Key/value pairs excluding `hash`.
///
/// Returns:
///     The query string a WebApp would send, with `hash` appended.
fn signed_init_data(fields: &[(&str, &str)]) -> String {
    let mut sorted = fields.to_vec();
    sorted.sort_unstable_by_key(|(key, _)| *key);
    let data_check_string = sorted
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut token_key =
        Hmac::<Sha256>::new_from_slice(b"WebAppData").expect("HMAC accepts the WebAppData key");
    token_key.update(BOT_TOKEN.as_bytes());
    let secret_key = token_key.finalize().into_bytes();

    let mut signature = Hmac::<Sha256>::new_from_slice(&secret_key)
        .expect("a SHA-256 HMAC digest is a valid HMAC key");
    signature.update(data_check_string.as_bytes());
    let hash = signature
        .finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();

    fields
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .chain(std::iter::once(format!("hash={hash}")))
        .collect::<Vec<_>>()
        .join("&")
}

/// Returns the same signed input with one flipped hash nibble.
pub(super) fn with_forged_hash(init_data: &str) -> String {
    let (fields, hash) = init_data
        .rsplit_once("&hash=")
        .expect("the fixture signer always appends hash last");
    let replacement = if hash.ends_with('0') { '1' } else { '0' };
    format!("{fields}&hash={}{}", &hash[..hash.len() - 1], replacement)
}

/// Unix seconds, moved off the last 300 ms of the current second so a one-second
/// boundary cannot flip an at-limit launch into the next second mid-request.
pub(super) fn stable_unix_now() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the test clock is after the Unix epoch");
    if now.subsec_millis() > 700 {
        thread::sleep(Duration::from_millis(350));
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the test clock is after the Unix epoch")
        .as_secs()
}

/// Signs a paired user launch at `auth_date`.
pub(super) fn signed_at(auth_date: u64) -> String {
    let auth_date = auth_date.to_string();
    signed_init_data(&[
        ("auth_date", auth_date.as_str()),
        ("query_id", "AAEAAQ"),
        ("user", "{\"id\":41,\"first_name\":\"Ada\"}"),
    ])
}

/// Builds the write handler and a thread that accepts every authenticated command.
///
/// A refused auth path returns before this thread is used. An accepted command
/// must not sit in the five-second reply wait, or a dropped guard looks like a timeout.
fn handler_with_acceptor() -> App {
    let (events_tx, events_rx) = std::sync::mpsc::sync_channel(8);
    thread::spawn(move || {
        while let Ok(event) = events_rx.recv() {
            accept(event);
        }
    });
    App {
        admission: Arc::new(RwLock::new(Admission {
            chats: vec![PAIRED_USER],
            labels: std::collections::BTreeMap::new(),
        })),
        token: Arc::new(Secret::new(BOT_TOKEN)),
        events_tx,
        stop: Arc::new(AtomicBool::new(false)),
        sockets: Arc::default(),
    }
}

/// Answers one authenticated event so the HTTP handler can finish.
fn accept(event: MiniAppApiRequest) {
    match event {
        MiniAppApiRequest::TradeTicks { reply, .. } => {
            let _ = reply.send(Ok(trade_ticks_ok()));
        }
        MiniAppApiRequest::OrderTicks { reply, .. } => {
            let _ = reply.send(Ok(live_ticks_ok()));
        }
        MiniAppApiRequest::CoinTicks { reply, .. } => {
            let _ = reply.send(Ok(super::dto::CoinTicksDto::default()));
        }
        MiniAppApiRequest::CoinHistory { reply, .. } => {
            let _ = reply.send(Ok(super::dto::CoinHistoryDto::default()));
        }
        MiniAppApiRequest::Detects {
            show_add_to_chart,
            reply,
            ..
        } => {
            // The switch the page sent comes back as the run id, so a test can see it arrived.
            let _ = reply.send(Ok(super::dto::DetectsDto {
                run: format!("show={show_add_to_chart}"),
                now_ms: 0,
                detects: Vec::new(),
            }));
        }
        MiniAppApiRequest::CancelOrder { reply, .. } => {
            let _ = reply.send(Ok(super::dto::CommandResultDto {
                ok: true,
                ..Default::default()
            }));
        }
        MiniAppApiRequest::PanicSell { reply, .. } => {
            let _ = reply.send(Ok(super::dto::CommandResultDto {
                ok: true,
                armed: Some(false),
                ..Default::default()
            }));
        }
        // The live channel's own tests (`live/tests.rs`) answer it with a feed; here it is refused.
        MiniAppApiRequest::LiveOpen { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::NotFound));
        }
        MiniAppApiRequest::Session { reply, .. } => {
            let _ = reply.send(Ok(()));
        }
        MiniAppApiRequest::ChartMarket { market, reply, .. } if market == "GONEUSDT" => {
            let _ = reply.send(Err(MiniAppApiError::MarketUnavailable));
        }
        MiniAppApiRequest::ChartMarket { market, reply, .. } => {
            // The market the page sent comes back as the coin, so a test can see it arrived.
            let _ = reply.send(Ok(super::dto::ChartMarketDto {
                core: "A".into(),
                market: market.clone(),
                coin: market,
                quote: "USDT".into(),
                futures: true,
                short_allowed: true,
                price_step: "0.01".into(),
                min_order_usd: Some(5.0),
                leverage: None,
                leverage_max: None,
                last_price: Some("1.5".into()),
                position: None,
            }));
        }
        MiniAppApiRequest::ChartIntent { intent, reply, .. } => {
            // An intent named `tap-gone` was never seen; any other has executed.
            let _ = reply.send(if intent == "tap-gone" {
                Ok(super::dto::IntentDto {
                    state: super::dto::IntentStateDto::Absent,
                    result: None,
                })
            } else {
                Ok(super::dto::IntentDto {
                    state: super::dto::IntentStateDto::Done,
                    result: Some(super::dto::CommandResultDto {
                        ok: true,
                        ..Default::default()
                    }),
                })
            });
        }
        MiniAppApiRequest::MarketsSearch { query, reply, .. } => {
            let _ = reply.send(Ok(super::dto::MarketsDto {
                markets: vec![super::dto::MarketHitDto {
                    market: query,
                    coin: "X".into(),
                    quote: "USDT".into(),
                    futures: false,
                }],
            }));
        }
        MiniAppApiRequest::ChartTrade {
            intent,
            command,
            reply,
            ..
        } => {
            // The parsed command comes back in `sent`, so a test reads what the route built.
            let _ = reply.send(Ok(super::dto::CommandResultDto {
                ok: true,
                sent: Some(super::dto::OrderSentDto {
                    side: command.route(),
                    price: format!("{command:?}"),
                    size: intent,
                    usd: 0.0,
                    planned_sell: None,
                    stop_pct: None,
                }),
                ..Default::default()
            }));
        }
        MiniAppApiRequest::Report { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::Rejected));
        }
        MiniAppApiRequest::Cores { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::Rejected));
        }
        MiniAppApiRequest::Orders { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::Rejected));
        }
        MiniAppApiRequest::Trades { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::Rejected));
        }
        MiniAppApiRequest::Strategies { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::Rejected));
        }
        MiniAppApiRequest::StrategyParams { reply, .. } => {
            let _ = reply.send(Err(MiniAppApiError::NotFound));
        }
        MiniAppApiRequest::StrategyEdit { reply, .. } => {
            let _ = reply.send(Ok(super::dto::StrategyEditResultDto {
                ok: true,
                ..Default::default()
            }));
        }
        MiniAppApiRequest::CoreSwitch { reply, .. }
        | MiniAppApiRequest::CancelAllOrders { reply, .. }
        | MiniAppApiRequest::StrategyToggle { reply, .. }
        | MiniAppApiRequest::CoreReconnect { reply, .. } => {
            let _ = reply.send(Ok(super::dto::CommandResultDto {
                ok: true,
                ..Default::default()
            }));
        }
        MiniAppApiRequest::CoresSwitch { cores, reply, .. } => {
            let n = u32::try_from(cores.len()).unwrap_or(u32::MAX);
            let _ = reply.send(Ok(super::dto::ScopeResultDto {
                ok: true,
                sent: n,
                requested: n,
                already: 0,
                offline: 0,
                error: None,
            }));
        }
        MiniAppApiRequest::Notify { reply, .. } | MiniAppApiRequest::NotifySave { reply, .. } => {
            let _ = reply.send(Ok(notify_ok()));
        }
    }
}

/// The settings document the acceptor returns for both notify routes.
fn notify_ok() -> super::dto::NotifyDto {
    super::dto::NotifyDto {
        settings: crate::telegram::notify::NotifySettings::default(),
        cores: vec![super::dto::NotifyCoreDto {
            id: 1,
            name: "A".into(),
            exchange: "Binance".into(),
        }],
        revision: 0,
        error: None,
        fault: None,
    }
}

/// Synthetic closed-trade response exercising the frozen optional wire fields.
fn trade_ticks_ok() -> super::dto::TradeTicksDto {
    use super::dto::*;
    TradeTicksDto {
        state: ChartStateDto::Ok,
        open_ms: 1000,
        close_ms: 2000,
        from_ms: Some(0),
        to_ms: Some(3000),
        entry_price: Some(10.0),
        exit_price: Some(11.0),
        levels: Some(vec![LevelDto {
            kind: LevelKindDto::Buy,
            price: 10.0,
        }]),
        ticks: Some(vec![(1500, 10.5, 2.0, 1)]),
        thinned_ms: Some(0),
        volume_bucket_ms: Some(1000),
        volume: Some(vec![(1000, 2.0, 3.0)]),
        exit_reason: Some("TakeProfit".into()),
        source: Some("recorder".into()),
        exchange: Some("CORE_A".into()),
        price_decimals: Some(4),
        ..Default::default()
    }
}

/// Synthetic live response keeps the nullable last timestamp on the wire.
fn live_ticks_ok() -> super::dto::LiveTicksDto {
    use super::dto::*;
    LiveTicksDto {
        state: ChartStateDto::Live,
        now_ms: 2000,
        last_tick_ms: None,
        entry_ms: 1000,
        entry_clock_text: "00:00:01".into(),
        entry_price: 10.0,
        mark_price: 10.5,
        levels: vec![LevelDto {
            kind: LevelKindDto::Entry,
            price: 10.0,
        }],
        ticks: vec![(1500, 10.5, 2.0, 1)],
        truncated: false,
        pnl_text: "+0.31 $".into(),
        pnl_sign: 1,
        change_text: "+0.10 %".into(),
        take_dist_text: "+0.84 %".into(),
        stop_dist_text: "-1.20 %".into(),
        price_decimals: 4,
        trade: None,
    }
}

/// Removing auth or parsing after dispatch would leak invalid chart requests onto the owner.
#[test]
fn chart_routes_reject_before_dispatch() {
    let (app, events) = handler_quiet();
    let now = stable_unix_now();
    let fresh = signed_at(now);
    let forged = with_forged_hash(&fresh);
    let stale = signed_at(now - 3601);
    let now_text = now.to_string();
    let stranger = signed_init_data(&[
        ("auth_date", &now_text),
        ("user", "{\"id\":42,\"first_name\":\"UNIT_01\"}"),
    ]);
    for (path, valid) in [
        (
            "/api/trade/ticks",
            r#"{"core":7,"rec_id":1,"range":"deal"}"#,
        ),
        (
            "/api/order/ticks",
            r#"{"core":7,"uid":"18446744073709551615"}"#,
        ),
    ] {
        for (auth, expected) in [
            (None, 401),
            (Some(forged.as_str()), 401),
            (Some(stale.as_str()), 401),
            (Some(stranger.as_str()), 403),
        ] {
            assert_eq!(post(&app, path, auth, valid).0, expected, "{path}");
            assert!(events.try_recv().is_err());
        }
        let unknown = format!("{},\"unknown\":true}}", &valid[..valid.len() - 1]);
        for body in ["[]", "null", unknown.as_str()] {
            assert_eq!(post(&app, path, Some(&fresh), body).0, 400, "{path}");
            assert!(events.try_recv().is_err());
        }
        let oversized = format!("{{\"padding\":\"{}\"}}", "x".repeat(16384));
        assert_eq!(post(&app, path, Some(&fresh), &oversized).0, 413);
        assert!(events.try_recv().is_err());
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("http://127.0.0.1{path}"))
            .header("content-type", "text/plain")
            .header("x-telegram-init-data", &fresh)
            .body(Body::from(valid.as_bytes().to_vec()))
            .unwrap();
        assert_eq!(app.handle(request).status().as_u16(), 415);
        assert!(events.try_recv().is_err());
        assert_eq!(get(&app, path).0, 405);
        let request = Request::builder()
            .method(Method::HEAD)
            .uri(format!("http://127.0.0.1{path}"))
            .body(Body::empty())
            .unwrap();
        let sibling = Request::builder()
            .method(Method::HEAD)
            .uri("http://127.0.0.1/api/orders")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.handle(request).status(), app.handle(sibling).status());
        assert!(events.try_recv().is_err());
    }
    for (path, body) in [
        (
            "/api/trade/ticks",
            r#"{"core":7,"rec_id":0,"range":"deal"}"#,
        ),
        (
            "/api/trade/ticks",
            r#"{"core":7,"rec_id":0,"new_rec_id":0,"range":"deal"}"#,
        ),
        (
            "/api/trade/ticks",
            r#"{"core":7,"rec_id":-1,"range":"deal"}"#,
        ),
        (
            "/api/trade/ticks",
            r#"{"core":7,"rec_id":0,"new_rec_id":-5,"range":"deal"}"#,
        ),
        ("/api/trade/ticks", r#"{"core":7,"rec_id":1,"range":"60"}"#),
        ("/api/order/ticks", r#"{"core":7,"uid":"1","span_s":300}"#),
        ("/api/order/ticks", r#"{"core":7,"uid":"1","since_ms":-1}"#),
        (
            "/api/order/ticks",
            r#"{"core":7,"uid":18446744073709551615}"#,
        ),
    ] {
        assert_eq!(post(&app, path, Some(&fresh), body).0, 400, "{body}");
        assert!(events.try_recv().is_err());
    }
}

/// Tuple-to-object or enum casing changes would break the chart frontend's frozen contract.
#[test]
fn chart_wire_contract_and_valid_routes() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    for range in ["deal", "30", "300"] {
        let body = format!(r#"{{"core":7,"rec_id":1,"range":"{range}"}}"#);
        let (status, response) = post(&app, "/api/trade/ticks", Some(&fresh), &body);
        assert_eq!(status, 200);
        let value: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(value["state"], "ok");
        assert_eq!(value["ticks"], serde_json::json!([[1500, 10.5, 2.0, 1]]));
        assert_eq!(value["levels"][0]["kind"], "buy");
        assert_eq!(value["volume"], serde_json::json!([[1000, 2.0, 3.0]]));
        assert_eq!(value["volume_bucket_ms"], 1000);
        assert_eq!(value["exit_reason"], "TakeProfit");
        assert!(value.get("retry_in_ms").is_none());
    }
    for body in [
        r#"{"core":7,"uid":"18446744073709551615","since_ms":0}"#,
        r#"{"core":7,"uid":"18446744073709551615"}"#,
    ] {
        let (status, response) = post(&app, "/api/order/ticks", Some(&fresh), body);
        assert_eq!(status, 200);
        let value: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(value["state"], "live");
        assert_eq!(value["ticks"], serde_json::json!([[1500, 10.5, 2.0, 1]]));
        assert_eq!(value["last_tick_ms"], serde_json::Value::Null);
        assert_eq!(value["entry_clock_text"], "00:00:01");
        assert!(value.get("trade").is_none());
    }
    let loading = super::dto::TradeTicksDto {
        state: super::dto::ChartStateDto::Loading,
        open_ms: 1000,
        close_ms: 2000,
        retry_in_ms: Some(1500),
        ..Default::default()
    };
    assert_eq!(
        serde_json::to_value(loading).unwrap(),
        serde_json::json!({
            "state":"loading", "open_ms":1000, "close_ms":2000, "retry_in_ms":1500
        })
    );
}

/// The authenticated HTTP path must carry both cache guards and keep host-formatted totals.
#[test]
fn mini_report_response_carries_the_host_window_and_scope() {
    use super::dto::{MoneyDto, ReportDto, ReportPeriodDto};

    let (app, events) = handler_quiet();
    let consumer = thread::spawn(move || {
        let event = events.recv_timeout(Duration::from_secs(2)).unwrap();
        let MiniAppApiRequest::Report { period, reply, .. } = event else {
            panic!("expected report");
        };
        assert_eq!(period, ReportPeriodDto::Yesterday);
        reply
            .send(Ok(ReportDto {
                scope: "grant-a".into(),
                valid_until_ms: 172800000,
                from: "1970-01-01".into(),
                to: "1970-01-01".into(),
                from_text: "01.01.1970 00:00".into(),
                to_text: "01.01.1970 23:59".into(),
                total: MoneyDto {
                    usdt: Some(-0.005),
                    text: Some("-0.01$".into()),
                    orders: 1,
                    trades: 0,
                    unknown_orders: 0,
                },
                by_exchange: vec![],
                by_core: vec![],
                days: vec![],
            }))
            .unwrap();
    });
    let fresh = signed_at(stable_unix_now());
    let (status, body) = post(
        &app,
        "/api/report",
        Some(&fresh),
        r#"{"period":"yesterday"}"#,
    );
    consumer.join().unwrap();
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["valid_until_ms"], 172800000);
    assert_eq!(json["scope"], "grant-a");
    assert_eq!(json["total"]["text"], "-0.01$");
    assert_eq!(json["total"]["trades"], 0);
}

/// A station replica row has no displayed id: its list row carries `rec_id` 0 and the recorder's
/// `new_rec_id`. If the route went back to requiring a positive `rec_id`, every closed-trade chart
/// on the station would answer 400 before the owner thread ever saw it, as it did in the field.
#[test]
fn station_trade_row_without_display_id_reaches_the_owner() {
    let (app, events) = handler_quiet();
    let consumer = thread::spawn(move || {
        let event = events.recv_timeout(Duration::from_secs(2)).unwrap();
        match event {
            MiniAppApiRequest::TradeTicks {
                core,
                rec_id,
                new_rec_id,
                reply,
                ..
            } => {
                let _ = reply.send(Ok(trade_ticks_ok()));
                (core, rec_id, new_rec_id)
            }
            _ => panic!("expected TradeTicks"),
        }
    });
    let fresh = signed_at(stable_unix_now());
    // Exactly the body the trade sheet (js/tabs/sheets/trade-sheet.js) builds from a station `TradeDto` row.
    let body = r#"{"core":7,"rec_id":0,"new_rec_id":901,"range":"deal"}"#;
    let (status, _) = post(&app, "/api/trade/ticks", Some(&fresh), body);
    assert_eq!(status, 200);
    assert_eq!(consumer.join().unwrap(), (7, 0, 901));
}

/// A rejected API call must leave one log line with route, status and reason token, and never a
/// raw path: dropping the line hides a whole class of refused requests again, and logging the
/// path as sent would let a client write arbitrary text into the station log.
#[test]
fn rejected_api_request_has_one_data_free_log_line() {
    assert_eq!(super::api_route_label("/js/app.js"), None);
    assert_eq!(
        super::api_route_label("/api/trade/ticks"),
        Some("/api/trade/ticks")
    );
    assert_eq!(super::api_route_label("/api/CORE_A/secret"), Some("other"));
    let rejected = super::status_response(StatusCode::BAD_REQUEST, "json");
    assert_eq!(
        super::rejection_line("/api/trade/ticks", &rejected).as_deref(),
        Some("[mini-api] rejected route=/api/trade/ticks status=400 reason=json")
    );
    let ok = super::json_response(StatusCode::OK, serde_json::json!({"ok": true}));
    assert_eq!(super::rejection_line("/api/trade/ticks", &ok), None);
}

/// Parsing through a JSON number would corrupt a full-width order id before dispatch.
#[test]
fn chart_order_id_reaches_event_losslessly() {
    let (app, events) = handler_quiet();
    let consumer = thread::spawn(move || {
        let event = events.recv_timeout(Duration::from_secs(2)).unwrap();
        match event {
            MiniAppApiRequest::OrderTicks {
                core,
                uid,
                since_ms,
                reply,
                ..
            } => {
                assert_eq!((core, uid, since_ms), (7, u64::MAX, Some(0)));
                reply.send(Ok(live_ticks_ok())).unwrap();
            }
            _ => panic!("wrong event"),
        }
    });
    let fresh = signed_at(stable_unix_now());
    assert_eq!(
        post(
            &app,
            "/api/order/ticks",
            Some(&fresh),
            r#"{"core":7,"uid":"18446744073709551615","since_ms":0}"#
        )
        .0,
        200
    );
    consumer.join().unwrap();
}

/// The closing transition must remain distinct from a final response carrying trade details.
#[test]
fn chart_v2_closing_and_closed_trade_serialize() {
    use super::dto::{ChartStateDto, TradeDto};
    let mut response = live_ticks_ok();
    response.state = ChartStateDto::Closing;
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["state"], "closing");
    assert!(value.get("trade").is_none());
    response.state = ChartStateDto::Closed;
    response.trade = Some(TradeDto {
        core: 7,
        core_name: "CORE_A".into(),
        exchange: "UNIT_01".into(),
        rec_id: 42,
        new_rec_id: 901,
        coin: "XALPHA".into(),
        market: None,
        side: "buy".into(),
        profit: None,
        profit_text: None,
        profit_pct: None,
        profit_pct_text: None,
        closed_at: 2,
        closed_text: "00:00:02".into(),
        closed_day: "1970-01-01".into(),
        closed_time_text: "00:00".into(),
        closed_short_text: "00:00".into(),
        opened_clock_text: "00:00:01".into(),
        closed_clock_text: "00:00:02".into(),
        entry_text: Some("10".into()),
        exit_text: Some("11".into()),
        exit_price: Some(1000.4),
        close_ms: Some(2000),
        qty_text: "1".into(),
        volume_text: None,
        duration_secs: Some(1),
        strategy: None,
        manual: true,
    });
    let value = serde_json::to_value(response).unwrap();
    assert_eq!(value["state"], "closed");
    assert_eq!(value["trade"]["rec_id"], 42);
    assert_eq!(value["trade"]["coin"], "XALPHA");
    assert_eq!(value["trade"]["exit_price"].as_f64(), Some(1000.4));
    assert_eq!(value["trade"]["close_ms"], 2000);
    assert_eq!(value["trade"]["closed_day"], "1970-01-01");
    assert_eq!(value["trade"]["closed_time_text"], "00:00");
    assert_eq!(value["trade"]["opened_clock_text"], "00:00:01");
    assert_eq!(value["trade"]["closed_clock_text"], "00:00:02");
    let mut legacy = value["trade"].clone();
    legacy.as_object_mut().unwrap().remove("closed_day");
    legacy.as_object_mut().unwrap().remove("closed_time_text");
    let old: TradeDto = serde_json::from_value(legacy).unwrap();
    assert!(old.closed_day.is_empty() && old.closed_time_text.is_empty());
    assert_eq!(old.market, None);
}

/// Posts one JSON write and returns the status plus the raw body.
fn post(app: &App, path: &str, init_data: Option<&str>, body: &str) -> (u16, String) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(format!("http://127.0.0.1{path}"))
        .header("host", "127.0.0.1")
        .header("content-type", "application/json");
    if let Some(init_data) = init_data {
        builder = builder.header("x-telegram-init-data", init_data);
    }
    let request = builder
        .body(Body::from(body.as_bytes().to_vec()))
        .expect("the fixture request is valid HTTP");
    let response = app.handle(request);
    let status = response.status();
    let mut reader = response.into_body().into_reader();
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .expect("the response body is readable");
    let text = String::from_utf8(bytes).expect("the response body is UTF-8 JSON");
    assert_ne!(
        status,
        StatusCode::GATEWAY_TIMEOUT,
        "{path} waited out the reply timeout; the acceptor did not run. body {text}"
    );
    (status.as_u16(), text)
}

/// Reads the compact `error` string from a JSON error body.
fn error_code(body: &str) -> Option<&str> {
    let rest = body.split_once("\"error\":\"")?.1;
    Some(rest.split_once('"')?.0)
}

/// `telegram/init_data.rs:verify_init_data` must keep a launch older than one hour
/// out of `POST /api/order/cancel` and `POST /api/panic`.
///
/// Mutation: drop the `auth_date` age check (`now - auth_date > 3600` returns
/// `Stale`). A captured Mini App launch then cancels orders and arms Panic Sell
/// an hour after the user closed the page. A missing or forged header stays 401
/// either way; those asserts are the controls that the route is not hard-coded
/// to reject.
#[test]
fn telegram_write_auth_date_past_one_hour_is_rejected() {
    let app = handler_with_acceptor();
    let now = stable_unix_now();
    let fresh = signed_at(now);
    let at_limit = signed_at(now.saturating_sub(INIT_DATA_MAX_AGE_SECS));
    let one_past = signed_at(now.saturating_sub(INIT_DATA_MAX_AGE_SECS + 1));
    let forged = with_forged_hash(&fresh);
    let routes = [
        (
            "/api/order/cancel",
            r#"{"core":1,"uid":"2","phase":"BuySet"}"#,
        ),
        ("/api/panic", r#"{"core":1,"market":"BTCUSDT","on":true}"#),
    ];

    for (path, body) in routes {
        let (status, text) = post(&app, path, None, body);
        assert_eq!(status, 401, "{path} without initData body {text}");
        assert_eq!(
            error_code(&text),
            Some("missing_init_data"),
            "{path} must name a missing credential, body {text}"
        );

        let (status, text) = post(&app, path, Some(&forged), body);
        assert_eq!(status, 401, "{path} forged hash body {text}");
        assert_eq!(
            error_code(&text),
            Some("hash"),
            "{path} must reject a forged hash, body {text}"
        );

        let (status, text) = post(&app, path, Some(&fresh), body);
        assert_eq!(
            status, 200,
            "{path} a launch from this second must reach the command, body {text}"
        );

        let (status, text) = post(&app, path, Some(&at_limit), body);
        assert_eq!(
            status, 200,
            "{path} a launch exactly {INIT_DATA_MAX_AGE_SECS}s old is still inside the hour, body {text}"
        );

        let (status, text) = post(&app, path, Some(&one_past), body);
        assert_eq!(
            status, 401,
            "{path} one second past the hour must not cancel or arm panic, body {text}"
        );
        assert_eq!(
            error_code(&text),
            Some("stale"),
            "{path} one second past the hour is a stale credential, body {text}"
        );
    }
}

/// `web.rs:CancelOrderBody` must reject a field the cancel route does not name.
///
/// Mutation: drop `deny_unknown_fields` on `CancelOrderBody`. A client can then
/// smuggle an extra field into `POST /api/order/cancel` and the order is still
/// cancelled. The same-shaped panic body is not this assertion.
#[test]
fn telegram_cancel_unknown_field_is_rejected() {
    let app = handler_with_acceptor();
    let init_data = signed_at(stable_unix_now());
    let (status, text) = post(
        &app,
        "/api/order/cancel",
        Some(&init_data),
        r#"{"core":1,"uid":"2","phase":"BuySet"}"#,
    );
    assert_eq!(
        status, 200,
        "a named cancel body must reach the command, body {text}"
    );

    // A page left open across the update that added `phase` names no leg, so nothing is cancelled.
    let (status, text) = post(
        &app,
        "/api/order/cancel",
        Some(&init_data),
        r#"{"core":1,"uid":"2"}"#,
    );
    assert_eq!(
        (status, error_code(&text)),
        (400, Some("json")),
        "a cancel that does not say which phase it saw must be refused, body {text}"
    );

    let (status, text) = post(
        &app,
        "/api/order/cancel",
        Some(&init_data),
        r#"{"core":1,"uid":"2","phase":"BuySet","note":1}"#,
    );
    assert_eq!(
        status, 400,
        "an unknown cancel field must be refused before the order is touched, body {text}"
    );
    assert_eq!(
        error_code(&text),
        Some("json"),
        "an unknown cancel field is a JSON refusal, body {text}"
    );
}

/// `web.rs:PanicSellBody` must reject a field the panic route does not name.
///
/// Mutation: drop `deny_unknown_fields` on `PanicSellBody`. `POST /api/panic`
/// then accepts a body the page never sends and still arms Panic Sell.
#[test]
fn telegram_panic_unknown_field_is_rejected() {
    let app = handler_with_acceptor();
    let init_data = signed_at(stable_unix_now());
    let (status, text) = post(
        &app,
        "/api/panic",
        Some(&init_data),
        r#"{"core":1,"market":"BTCUSDT","on":true}"#,
    );
    assert_eq!(
        status, 200,
        "a named panic body must reach the command, body {text}"
    );

    let (status, text) = post(
        &app,
        "/api/panic",
        Some(&init_data),
        r#"{"core":1,"market":"BTCUSDT","on":true,"note":1}"#,
    );
    assert_eq!(
        status, 400,
        "an unknown panic field must be refused before Panic Sell changes, body {text}"
    );
    assert_eq!(
        error_code(&text),
        Some("json"),
        "an unknown panic field is a JSON refusal, body {text}"
    );
}

/// `web.rs:App::handle` must refuse a panic `market` longer than 64 bytes and
/// accept one of exactly 64 bytes.
///
/// Mutation: drop the `parsed.market.len() > MAX_MARKET_BYTES` guard. A 65-byte
/// market then arms Panic Sell. The 64-byte request is the at-limit half: it
/// must still reach the command, so the refusal is the length rather than a
/// blanket 400.
#[test]
fn telegram_panic_market_over_64_bytes_is_rejected() {
    let app = handler_with_acceptor();
    let init_data = signed_at(stable_unix_now());
    let at_limit = "A".repeat(MAX_MARKET_BYTES);
    let one_past = "A".repeat(MAX_MARKET_BYTES + 1);

    let (status, text) = post(
        &app,
        "/api/panic",
        Some(&init_data),
        &format!(r#"{{"core":1,"market":"{at_limit}","on":true}}"#),
    );
    assert_eq!(
        status, 200,
        "a market of exactly {MAX_MARKET_BYTES} bytes must reach Panic Sell, body {text}"
    );

    let (status, text) = post(
        &app,
        "/api/panic",
        Some(&init_data),
        &format!(r#"{{"core":1,"market":"{one_past}","on":false}}"#),
    );
    assert_eq!(
        status, 400,
        "a market of {MAX_MARKET_BYTES} + 1 bytes must not arm Panic Sell, body {text}"
    );
    assert_eq!(
        error_code(&text),
        Some("json"),
        "an overlong market is the same JSON refusal as a bad body, body {text}"
    );
}

/// `web.rs` route arms `/api/core/switch`, `/api/cores/switch`, `/api/core/cancel_all`,
/// `/api/strategy/toggle` and `/api/core/reconnect` must authenticate through `handle_api`.
///
/// Mutation: one arm parses its body and sends the command without the
/// initData HMAC, freshness and paired-chat check. Anyone holding the tunnel URL
/// can then stop trading, cancel every order, toggle strategies or reconnect the owner's cores. The fresh
/// paired launch reaching 200 is the control that the routes are not hard-coded
/// to reject.
#[test]
fn telegram_core_control_routes_require_fresh_paired_init_data() {
    let app = handler_with_acceptor();
    let now = stable_unix_now();
    let fresh = signed_at(now);
    let one_past = signed_at(now.saturating_sub(INIT_DATA_MAX_AGE_SECS + 1));
    let forged = with_forged_hash(&fresh);
    let now_text = now.to_string();
    let stranger = signed_init_data(&[
        ("auth_date", now_text.as_str()),
        ("query_id", "AAEAAQ"),
        ("user", "{\"id\":42,\"first_name\":\"Eve\"}"),
    ]);
    let routes = [
        (
            "/api/core/switch",
            r#"{"core":1,"switch":"trading","on":false}"#,
        ),
        (
            "/api/cores/switch",
            r#"{"cores":[1,2],"switch":"auto_detect","on":false}"#,
        ),
        ("/api/core/cancel_all", r#"{"core":1}"#),
        ("/api/strategy/toggle", r#"{"core":1,"id":"7","on":true}"#),
        (
            "/api/strategy/edit",
            r#"{"core":1,"targets":[{"id":"7","revision":5}],"fields":{"OrderSize":"25"}}"#,
        ),
        ("/api/core/reconnect", r#"{"core":1}"#),
    ];

    for (path, body) in routes {
        let (status, text) = post(&app, path, None, body);
        assert_eq!(status, 401, "{path} without initData body {text}");
        assert_eq!(
            error_code(&text),
            Some("missing_init_data"),
            "{path} body {text}"
        );

        let (status, text) = post(&app, path, Some(&forged), body);
        assert_eq!(status, 401, "{path} forged hash body {text}");
        assert_eq!(error_code(&text), Some("hash"), "{path} body {text}");

        let (status, text) = post(&app, path, Some(&one_past), body);
        assert_eq!(status, 401, "{path} stale launch body {text}");
        assert_eq!(error_code(&text), Some("stale"), "{path} body {text}");

        let (status, text) = post(&app, path, Some(&stranger), body);
        assert_ne!(
            status, 200,
            "{path} a validly signed but unpaired user must not reach the core, body {text}"
        );

        let (status, text) = post(&app, path, Some(&fresh), body);
        assert_eq!(
            status, 200,
            "{path} a fresh paired launch must reach the command, body {text}"
        );
    }
}

/// `dto.rs:id_text` carries ids past 2^53 through the DTO JSON and back through the command
/// bodies unchanged.
///
/// Mutation: drop `serialize_with` on `StrategyDto.id` or `deserialize_with` on the bodies. The id
/// then goes out as a JSON number the page rounds, or a string body is rejected as `json`, and the
/// strategy toggle never reaches its handler. Oracle: `u64::MAX` and a negative stored id
/// -1234567890123456789 read as `u64` (17212176183586094827) survive both directions.
#[test]
fn big_ids_round_trip_as_decimal_strings() {
    for id in [u64::MAX, (-1_234_567_890_123_456_789_i64) as u64] {
        let dto = StrategyDto {
            id,
            name: "S".into(),
            kind: String::new(),
            checked: true,
            active: None,
            wanted: None,
            pending: None,
            coins: Vec::new(),
        };
        let json = serde_json::to_value(&dto).expect("serialize");
        let text = id.to_string();
        assert_eq!(json["id"], serde_json::Value::String(text.clone()));

        let body = format!(r#"{{"core":1,"id":"{text}","on":true}}"#);
        let toggle: StrategyToggleBody = serde_json::from_str(&body).expect("toggle body");
        assert_eq!(toggle.id, id);
        let body = format!(r#"{{"core":1,"uid":"{text}","phase":"BuySet"}}"#);
        let cancel: CancelOrderBody = serde_json::from_str(&body).expect("cancel body");
        assert_eq!(cancel.uid, id);
    }
    assert!(serde_json::from_str::<StrategyToggleBody>(r#"{"core":1,"id":7,"on":true}"#).is_err());
    let mut out = Vec::new();
    id_text::serialize(&7, &mut serde_json::Serializer::new(&mut out)).expect("serialize");
    assert_eq!(out, br#""7""#);
}

/// The running flag is additive: an older payload reads as unknown, and the page always gets
/// the key, `null` for unknown, so it never mistakes a stopped strategy for a missing field.
///
/// Mutation: drop `#[serde(default)]` on `StrategyDto.active` (the older payload no longer
/// parses), or skip serializing `None` (the key disappears and `false` and unknown look alike to
/// a page that tests the key). Oracle: literal JSON values.
#[test]
fn strategy_active_is_additive_and_always_serialized() {
    let old = serde_json::json!({"id":"7", "name":"UNIT_01", "checked":true, "wanted":null, "pending":null});
    let mut dto: StrategyDto = serde_json::from_value(old).unwrap();
    assert_eq!(dto.active, None);
    assert_eq!(
        serde_json::to_value(&dto).unwrap()["active"],
        serde_json::Value::Null
    );
    dto.active = Some(false);
    assert_eq!(
        serde_json::to_value(&dto).unwrap()["active"],
        serde_json::json!(false)
    );
}

/// Older station strategy payloads remain readable and empty coin lists stay on the wire.
#[test]
fn strategy_coins_are_additive_and_always_serialized() {
    let old = serde_json::json!({"id":"7", "name":"UNIT_01", "checked":true, "wanted":null, "pending":null});
    let mut dto: StrategyDto = serde_json::from_value(old).unwrap();
    assert_eq!(
        serde_json::to_value(&dto).unwrap()["coins"],
        serde_json::json!([])
    );
    dto.coins = vec![
        super::dto::CoinRefDto {
            coin: "XALPHA".into(),
            market: "XALPHAUSDT".into(),
        },
        super::dto::CoinRefDto {
            coin: "XBETA".into(),
            market: "XBETAUSDT".into(),
        },
    ];
    assert_eq!(
        serde_json::to_value(&dto).unwrap()["coins"],
        serde_json::json!([{"coin":"XALPHA", "market":"XALPHAUSDT"}, {"coin":"XBETA", "market":"XBETAUSDT"}])
    );
}

/// Market charts must use authenticated typed requests and refuse excess or unknown input.
#[test]
fn coin_ticks_route_bounds_and_rejection_log() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    for tf in ["ticks", "1m", "5m", "15m"] {
        let body = serde_json::json!({"core":7, "market":"XALPHAUSDT", "tf":tf}).to_string();
        assert_eq!(post(&app, "/api/coin/ticks", Some(&fresh), &body).0, 200);
        assert_ne!(post(&app, "/api/coin/ticks", None, &body).0, 200);
    }
    for body in [
        serde_json::json!({"core":7,"market":"X".repeat(64),"tf":"ticks"}),
        serde_json::json!({"core":7,"market":"\u{00e9}".repeat(32),"tf":"ticks"}),
    ] {
        assert_eq!(
            post(&app, "/api/coin/ticks", Some(&fresh), &body.to_string()).0,
            200
        );
    }
    for body in [
        serde_json::json!({"core":7,"market":"","tf":"ticks"}),
        serde_json::json!({"core":7,"market":"X".repeat(65),"tf":"ticks"}),
        serde_json::json!({"core":7,"market":"\u{00e9}".repeat(33),"tf":"ticks"}),
        serde_json::json!({"core":7,"market":"XALPHAUSDT","tf":"ticks","extra":true}),
        serde_json::json!({"core":7,"market":"XALPHAUSDT","tf":"ticks","since_ms":-1}),
    ] {
        assert_eq!(
            post(&app, "/api/coin/ticks", Some(&fresh), &body.to_string()).0,
            400
        );
    }
    let rejected = super::status_response(StatusCode::BAD_REQUEST, "json");
    assert_eq!(
        super::rejection_line("/api/coin/ticks", &rejected).as_deref(),
        Some("[mini-api] rejected route=/api/coin/ticks status=400 reason=json")
    );
}

/// One `POST /api/session` over a real socket; returns the HTTP status code.
fn session_over_socket(port: u16, init_data: &str) -> u16 {
    use std::io::Write;
    let mut stream =
        std::net::TcpStream::connect(("127.0.0.1", port)).expect("the listener accepts");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    // Telegram sends initData URL-encoded; raw JSON quotes are not a valid header value.
    let init_data: String = init_data
        .chars()
        .map(|c| match c {
            '{' | '}' | '"' | ',' | ':' => format!("%{:02X}", c as u32),
            c => c.to_string(),
        })
        .collect();
    let request = [
        "POST /api/session HTTP/1.1".to_string(),
        "Host: 127.0.0.1".to_string(),
        "Content-Type: application/json".to_string(),
        format!("X-Telegram-Init-Data: {init_data}"),
        "Content-Length: 2".to_string(),
        "Connection: close".to_string(),
        String::new(),
        "{}".to_string(),
    ]
    .join("\r\n");
    stream.write_all(request.as_bytes()).expect("request sent");
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    answer
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .expect("an HTTP status line")
}

/// A pairing or an unpairing reaches the running listener in place (STATION.md §9, question 36:
/// restarting it for a new chat gave the tunnel a new address): the next request of a removed chat
/// is refused, and of a newly paired one admitted — on the same port.
#[test]
fn admission_changes_reach_the_running_listener() {
    let mut server = super::MiniAppServer::bind(super::MiniAppServerConfig {
        token: Secret::new(BOT_TOKEN),
        authorized_chat_ids: vec![PAIRED_USER],
    })
    .expect("loopback bind");
    let events = server.take_events().expect("event receiver");
    thread::spawn(move || {
        while let Ok(event) = events.recv() {
            accept(event);
        }
    });
    let port = server.port();
    let launch = signed_at(stable_unix_now());
    assert_eq!(session_over_socket(port, &launch), 200);
    server.update(Vec::new(), std::collections::BTreeMap::new());
    assert_eq!(session_over_socket(port, &launch), 403);
    server.update(vec![PAIRED_USER], std::collections::BTreeMap::new());
    assert_eq!(session_over_socket(port, &launch), 200);
    server.stop();
}

/// Moving Report back into the header would hide the way home and remove it from swipes.
/// Pin the labelled bar, the single More entry and the absence of the retired balances route.
#[test]
fn mini_app_nav_starts_with_report_and_keeps_settings_in_more() {
    const HTML: &str = include_str!("index.html");
    assert!(!HTML.contains("data-tab=\"balances\""));
    assert!(!HTML.contains("/api/balances"));
    for asset in super::assets::ASSETS {
        assert!(
            !asset.body.contains("data-tab=\"balances\""),
            "{}",
            asset.path
        );
        assert!(!asset.body.contains("/api/balances"), "{}", asset.path);
    }
    assert_eq!(
        nav_tabs(HTML),
        ["report", "deals", "cores", "detects", "strategies", "chart"]
    );
    let header = &HTML[HTML.find("<header").expect("index.html has a header")
        ..HTML.find("</header>").expect("the header is closed")];
    assert_eq!(header.matches("<button").count(), 1);
    assert!(header.contains("id=\"app-more\""));
    assert!(!header.contains("data-tab="));
    let more = include_str!("js/ui/more.js");
    assert!(more.contains("mini_tab_settings"));
    assert!(more.contains("app-fullscreen"));
    let nav = HTML.split_once("<nav ").expect("nav").1;
    for cell in nav.split("<button ").skip(1) {
        let button = cell.split_once("</button>").expect("closed button").0;
        assert!(button.contains("class=\"nav-icon\""));
        assert!(button.contains("class=\"nav-label\""));
    }
}

/// `data-tab` values of the bottom-bar buttons, in document order.
fn nav_tabs(html: &str) -> Vec<&str> {
    let start = html
        .find("<nav id=\"app-nav\"")
        .expect("index.html has #app-nav");
    let nav = &html[start..];
    let end = nav.find("</nav>").expect("nav is closed");
    let nav = &nav[..end];
    let mut tabs = Vec::new();
    let mut rest = nav;
    let needle = "data-tab=\"";
    while let Some(at) = rest.find(needle) {
        let after = &rest[at + needle.len()..];
        let quote = after.find('"').expect("data-tab is quoted");
        tabs.push(&after[..quote]);
        rest = &after[quote + 1..];
    }
    tabs
}

/// The answer to one GET: status, `content-type`, `cache-control` and body.
struct Typed {
    status: u16,
    content_type: String,
    cache: String,
    body: String,
}

/// GET one path and keep the content type and cache policy beside the status and body.
fn get_typed(app: &App, path: &str) -> Typed {
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("http://127.0.0.1{path}"))
        .header("host", "127.0.0.1")
        .body(Body::from(Vec::new()))
        .expect("the fixture request is valid HTTP");
    let response = app.handle(request);
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut reader = response.into_body().into_reader();
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .expect("the response body is readable");
    Typed {
        status,
        content_type,
        cache,
        body: String::from_utf8(bytes).expect("UTF-8"),
    }
}

/// The page is served whole under the versioned prefix: every module as JavaScript (a module
/// script refuses any other type), every stylesheet and the generated theme as CSS, each cached as
/// `immutable` for a year; the page itself `no-store`, with the prefix, a preload line per module
/// and the labels filled in. A path outside the table, a page file without the prefix, and one
/// under another version's prefix are all 404.
///
/// Mutation: serve a module as `text/plain`, drop `/theme.css`, forget to fill
/// `__MODULE_PRELOADS__` or `__ASSET_BASE__`, cache the page, leave a file `no-store`, or answer a
/// file under a prefix that is not the current one. The WebView then refuses the module, loses
/// every chart line colour, waits one round trip per import level, asks for paths nothing
/// serves, keeps stale labels and an old prefix, refetches ~100 files on every open, or caches a
/// different build's module forever under that URL.
#[test]
fn the_page_modules_stylesheets_and_theme_are_served() {
    let (app, _rx) = handler_quiet();
    let base = super::assets::base();
    for asset in super::assets::ASSETS {
        let url = format!("{base}{}", asset.path);
        let got = get_typed(&app, &url);
        assert_eq!(got.status, 200, "{url}");
        assert_eq!(got.content_type, asset.content_type, "{url}");
        assert_eq!(got.body, asset.body, "{url}");
        assert_eq!(got.cache, "max-age=31536000, immutable", "{url}");
        let expect = if asset.path.ends_with(".js") {
            "text/javascript; charset=utf-8"
        } else {
            "text/css; charset=utf-8"
        };
        assert_eq!(got.content_type, expect, "{url}");
        assert_eq!(
            get_typed(&app, asset.path).status,
            404,
            "{} unversioned",
            asset.path
        );
    }
    let theme = get_typed(&app, &format!("{base}/theme.css"));
    assert_eq!(
        (theme.status, theme.content_type.as_str()),
        (200, "text/css; charset=utf-8")
    );
    assert_eq!(theme.cache, "max-age=31536000, immutable");
    assert!(theme.body.contains("--term-dark-entry:"));
    assert_eq!(get_typed(&app, "/theme.css").status, 404);
    let page = get_typed(&app, "/");
    assert_eq!(page.status, 200);
    assert_eq!(page.cache, "no-store");
    let page = page.body;
    assert!(page.contains(&format!(
        "<link rel=\"modulepreload\" href=\"{base}/js/app.js\">"
    )));
    assert!(page.contains(&format!(
        "<link rel=\"modulepreload\" href=\"{base}/js/core/api.js\">"
    )));
    assert!(page.contains(&format!(
        "<link rel=\"stylesheet\" href=\"{base}/theme.css\">"
    )));
    assert!(page.contains(&format!(
        "<script type=\"module\" src=\"{base}/js/app.js\">"
    )));
    assert!(!page.contains("__"), "a placeholder is left in the page");
    // Another version's prefix: same shape, different hash.
    let other = format!("/v/{}", "0".repeat(base.len() - 3));
    assert_ne!(other, base);
    assert_eq!(get_typed(&app, &format!("{other}/js/app.js")).status, 404);
    assert_eq!(
        get_typed(&app, &format!("{base}/js/missing.js")).status,
        404
    );
    assert_eq!(get_typed(&app, &format!("{base}js/app.js")).status, 404);
    assert_eq!(get_typed(&app, "/app.js").status, 404);
    assert_eq!(get_typed(&app, "/app.css").status, 404);
}

/// Builds a handler whose channel is not consumed, so a request that built an event is visible.
fn handler_quiet() -> (App, std::sync::mpsc::Receiver<MiniAppApiRequest>) {
    let (events_tx, events_rx) = std::sync::mpsc::sync_channel(8);
    let app = App {
        admission: Arc::new(RwLock::new(Admission {
            chats: vec![PAIRED_USER],
            labels: std::collections::BTreeMap::new(),
        })),
        token: Arc::new(Secret::new(BOT_TOKEN)),
        events_tx,
        stop: Arc::new(AtomicBool::new(false)),
        sockets: Arc::default(),
    };
    (app, events_rx)
}

/// GET one path. Notify routes are POST-only.
fn get(app: &App, path: &str) -> (u16, String) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("http://127.0.0.1{path}"))
        .header("host", "127.0.0.1")
        .body(Body::from(Vec::new()))
        .expect("the fixture request is valid HTTP");
    let response = app.handle(request);
    let status = response.status();
    let mut reader = response.into_body().into_reader();
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .expect("the response body is readable");
    let text = String::from_utf8(bytes).expect("the response body is UTF-8 JSON");
    (status.as_u16(), text)
}

/// `POST /api/notify` and `POST /api/notify/save` refuse a bad launch, a non-object, an oversize
/// body, and a save body with no `settings`, and they do that before an event is built.
///
/// Mutation: parse the save body after `try_send`, or skip the initData check on these two arms.
/// A stranger then writes another chat's notification file, or a non-object becomes a command.
/// Oracle: the statuses below, and `try_recv` stays empty.
#[test]
fn notify_routes_reject_bad_input_before_an_event_is_built() {
    let (app, events) = handler_quiet();
    let now = stable_unix_now();
    let fresh = signed_at(now);
    let one_past = signed_at(now.saturating_sub(INIT_DATA_MAX_AGE_SECS + 1));
    let forged = with_forged_hash(&fresh);
    let now_text = now.to_string();
    let stranger = signed_init_data(&[
        ("auth_date", now_text.as_str()),
        ("query_id", "AAEAAQ"),
        ("user", "{\"id\":42,\"first_name\":\"Eve\"}"),
    ]);
    let routes = ["/api/notify", "/api/notify/save"];

    for path in routes {
        let (status, text) = get(&app, path);
        assert_eq!(status, 405, "{path} GET body {text}");
        assert_eq!(error_code(&text), Some("method"), "{path} body {text}");
        assert!(events.try_recv().is_err(), "{path} GET built an event");

        let (status, text) = post(&app, path, None, "{}");
        assert_eq!(status, 401, "{path} without initData body {text}");
        assert_eq!(error_code(&text), Some("missing_init_data"));
        assert!(
            events.try_recv().is_err(),
            "{path} missing initData built an event"
        );

        let (status, text) = post(&app, path, Some(&forged), "{}");
        assert_eq!(status, 401, "{path} forged hash body {text}");
        assert_eq!(error_code(&text), Some("hash"));
        assert!(
            events.try_recv().is_err(),
            "{path} forged hash built an event"
        );

        let (status, text) = post(&app, path, Some(&one_past), "{}");
        assert_eq!(status, 401, "{path} stale launch body {text}");
        assert_eq!(error_code(&text), Some("stale"));
        assert!(
            events.try_recv().is_err(),
            "{path} stale launch built an event"
        );

        let (status, text) = post(&app, path, Some(&stranger), "{}");
        assert_eq!(status, 403, "{path} unpaired body {text}");
        assert_eq!(error_code(&text), Some("unpaired"));
        assert_ne!(status, 200);
        assert!(events.try_recv().is_err(), "{path} unpaired built an event");

        let (status, text) = post(&app, path, Some(&fresh), "[]");
        assert_eq!(status, 400, "{path} non-object body {text}");
        assert_eq!(error_code(&text), Some("json"));
        assert!(
            events.try_recv().is_err(),
            "{path} non-object built an event"
        );

        let over = "x".repeat(usize::try_from(super::MAX_BODY_BYTES).unwrap() + 1);
        let (status, text) = post(&app, path, Some(&fresh), &over);
        assert_eq!(status, 413, "{path} oversize body {text}");
        assert_eq!(error_code(&text), Some("body"));
        assert!(events.try_recv().is_err(), "{path} oversize built an event");
    }

    let (status, text) = post(&app, "/api/notify/save", Some(&fresh), "{}");
    assert_eq!(status, 400, "save without settings body {text}");
    assert_eq!(error_code(&text), Some("json"));
    assert!(
        events.try_recv().is_err(),
        "missing settings built an event"
    );

    let (status, text) = post(&app, "/api/notify/save", Some(&fresh), r#"{"settings":{}}"#);
    assert_eq!(status, 400, "save without revision body {text}");
    assert_eq!(error_code(&text), Some("json"));
    assert!(
        events.try_recv().is_err(),
        "missing revision built an event"
    );

    let (status, text) = post(
        &app,
        "/api/notify/save",
        Some(&fresh),
        r#"{"settings":{},"revision":0,"extra":1}"#,
    );
    assert_eq!(status, 400, "save with an unknown field body {text}");
    assert_eq!(error_code(&text), Some("json"));
    assert!(
        events.try_recv().is_err(),
        "an unknown field built an event"
    );
}

/// A fresh paired launch reaches both notify routes. They are not hard-coded rejects.
///
/// Mutation: answer 403 before the consumer, or leave the new variants out of `accept`.
/// The page then cannot load or store settings. Oracle: 200 and the acceptor's document.
#[test]
fn notify_routes_accept_a_fresh_paired_launch() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    let expected = serde_json::to_string(&notify_ok()).expect("acceptor document");

    let (status, text) = post(&app, "/api/notify", Some(&fresh), "{}");
    assert_eq!(status, 200, "read body {text}");
    assert_eq!(text, expected);

    let (status, text) = post(
        &app,
        "/api/notify/save",
        Some(&fresh),
        r#"{"settings":{},"revision":0}"#,
    );
    assert_eq!(status, 200, "save body {text}");
    assert_eq!(text, expected);
}

/// Compact JSON the Mini App reads. Field order is the struct order `serde_json::to_vec` writes.
///
/// Mutation: skip `error` when it is null, or rename a settings field. The form then misses a
/// key or reads a different default. Oracle: these exact strings.
#[test]
fn notify_dto_default_json_is_the_compact_document() {
    use crate::telegram::notify::{CoreScope, NotifySettings};

    let settings = NotifySettings::default();
    assert_eq!(
        serde_json::to_string(&settings).expect("settings"),
        r#"{"trades":{"on":false,"cores":{"kind":"all"},"min_volume_usd":null,"profit_at_least_usd":null,"loss_at_least_usd":null},"down":{"on":false,"after_minutes":5}}"#
    );
    assert_eq!(
        serde_json::to_string(&CoreScope::Only(vec![1, 2])).expect("only"),
        r#"{"kind":"only","ids":[1,2]}"#
    );

    let dto = super::dto::NotifyDto {
        settings,
        cores: vec![super::dto::NotifyCoreDto {
            id: 1,
            name: "A".into(),
            exchange: "Binance".into(),
        }],
        revision: 0,
        error: None,
        fault: None,
    };
    assert_eq!(
        serde_json::to_string(&dto).expect("dto"),
        r#"{"settings":{"trades":{"on":false,"cores":{"kind":"all"},"min_volume_usd":null,"profit_at_least_usd":null,"loss_at_least_usd":null},"down":{"on":false,"after_minutes":5}},"cores":[{"id":1,"name":"A","exchange":"Binance"}],"revision":0,"error":null,"fault":null}"#
    );
}

/// `/api/detects` is an authenticated read like every other route: no initData, a stale one or
/// an unknown body field never reaches the consumer, the switch reaches it as sent, an empty body
/// means the terminal's default (off), and a GET is refused.
#[test]
fn detects_route_requires_fresh_paired_init_data_and_carries_the_switch() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    let (status, body) = post(&app, "/api/detects", Some(&fresh), "{}");
    assert_eq!(status, 200);
    assert!(body.contains("\"run\":\"show=false\""), "{body}");
    let (status, body) = post(
        &app,
        "/api/detects",
        Some(&fresh),
        r#"{"show_add_to_chart":true}"#,
    );
    assert_eq!(status, 200);
    assert!(body.contains("\"run\":\"show=true\""), "{body}");
    assert_eq!(post(&app, "/api/detects", None, "{}").0, 401);
    let stale = signed_at(stable_unix_now().saturating_sub(3601));
    assert_eq!(post(&app, "/api/detects", Some(&stale), "{}").0, 401);
    assert_eq!(
        post(&app, "/api/detects", Some(&fresh), r#"{"extra":1}"#).0,
        400
    );
    assert_eq!(
        post(
            &app,
            "/api/detects",
            Some(&fresh),
            r#"{"show_add_to_chart":"yes"}"#
        )
        .0,
        400
    );
    assert_eq!(get(&app, "/api/detects").0, 405);
    assert_eq!(super::api_route_label("/api/detects"), Some("/api/detects"));
}

/// One valid body per chart trading route, each with a well-formed `intent`.
const CHART_WRITES: [(&str, &str); 7] = [
    (
        "/api/chart/order",
        r#"{"core":3,"market":"BTCUSDT","side":"long","price":"64000.5","usd":25,"take_pct":1.5,"stop_pct":null,"intent":"tap-0001"}"#,
    ),
    (
        "/api/chart/move",
        r#"{"core":3,"uid":"18446744073709551615","phase":"SellSet","price":"0.00012","line":"stop","intent":"tap-0002"}"#,
    ),
    (
        "/api/chart/take",
        r#"{"core":3,"market":"BTCUSDT","price":"65000","intent":"tap-0003"}"#,
    ),
    (
        "/api/chart/cancel_buys",
        r#"{"core":3,"market":"BTCUSDT","intent":"tap-0004"}"#,
    ),
    (
        "/api/chart/join",
        r#"{"core":3,"market":"BTCUSDT","side":"short","intent":"tap-0005"}"#,
    ),
    (
        "/api/chart/split",
        r#"{"core":3,"market":"BTCUSDT","intent":"tap-0006"}"#,
    ),
    (
        "/api/chart/leverage",
        r#"{"core":3,"market":"BTCUSDT","leverage":10,"intent":"tap-0007"}"#,
    ),
];

/// Every chart trading route turns a valid body into exactly the command its fields name — the
/// price read from its decimal string, the uid losslessly — and carries the page's `intent`.
///
/// Mutation: swap two arms of `chart_trade_command` (join answering as split), read the price
/// through a float that rounds, or drop the intent. The commands asserted here are written out by
/// hand from the bodies above, not read back from the parser.
#[test]
fn chart_trade_routes_build_the_command_they_name() {
    use super::dto::{ChartTradeDto as C, OrderLineDto, TradeSideDto};
    let market = || "BTCUSDT".to_string();
    let expected = [
        C::Order {
            core: 3,
            market: market(),
            side: TradeSideDto::Long,
            price: 64000.5,
            usd: 25.0,
            take_pct: Some(1.5),
            stop_pct: None,
        },
        C::Move {
            core: 3,
            uid: u64::MAX,
            phase: "SellSet".into(),
            line: OrderLineDto::Stop,
            price: 0.00012,
        },
        C::Take {
            core: 3,
            market: market(),
            price: 65000.0,
        },
        C::CancelBuys {
            core: 3,
            market: market(),
        },
        C::Join {
            core: 3,
            market: market(),
            short: true,
        },
        C::Split {
            core: 3,
            market: market(),
        },
        C::Leverage {
            core: 3,
            market: market(),
            leverage: 10.0,
        },
    ];
    let (app, events) = handler_quiet();
    let fresh = signed_at(stable_unix_now());
    for (index, ((path, body), want)) in CHART_WRITES.iter().zip(expected).enumerate() {
        // Nobody answers on the quiet handler, so the HTTP side times out after the event is
        // built; the event is what this test reads.
        let handle = {
            let app = app.clone();
            let fresh = fresh.clone();
            let (path, body) = (path.to_string(), body.to_string());
            thread::spawn(move || {
                let request = Request::builder()
                    .method(Method::POST)
                    .uri(format!("http://127.0.0.1{path}"))
                    .header("host", "127.0.0.1")
                    .header("content-type", "application/json")
                    .header("x-telegram-init-data", fresh)
                    .body(Body::from(body.into_bytes()))
                    .expect("valid request");
                let _ = app.handle(request);
            })
        };
        let event = events
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("{path} built no event"));
        match event {
            MiniAppApiRequest::ChartTrade {
                chat_id,
                intent,
                command,
                reply,
                ..
            } => {
                assert_eq!(chat_id, PAIRED_USER);
                assert_eq!(intent, format!("tap-000{}", index + 1), "{path}");
                assert_eq!(command, want, "{path}");
                // Answer so the handler thread ends now rather than at its reply timeout.
                let _ = reply.send(Err(MiniAppApiError::Rejected));
            }
            _ => panic!("{path} built another event"),
        }
        handle.join().expect("handler thread");
        assert_eq!(super::api_route_label(path), Some(*path));
        assert_eq!(get(&app, path).0, 405, "{path} must be POST-only");
    }
}

/// A chart trading body that is not exactly a command is refused with `400 json` before any event
/// is built: an unknown field, a missing or malformed `intent`, a price the parser would have
/// taken from `str::parse` (`1e5`, `inf`, a sign), an amount or a percent that is not positive, a
/// market past 64 bytes, a side or line the routes do not name.
///
/// Mutation: parse the price with `str::parse::<f64>`, accept a 7-character intent, or let a
/// zero amount through. A tap then becomes an order at an exponent-read price, a retry key the
/// host cannot tell apart from another tap, or a zero-size order. Oracle: the status and an empty
/// event channel.
#[test]
fn chart_trade_routes_refuse_a_malformed_body_before_dispatch() {
    let (app, events) = handler_quiet();
    let fresh = signed_at(stable_unix_now());
    let long_market = "M".repeat(MAX_MARKET_BYTES + 1);
    let bad = [
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":25,"intent":"tap-0001","extra":1}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":25}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":25,"intent":"tap-001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":25,"intent":"tap 00001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1e5","usd":25,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"inf","usd":25,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"-1","usd":25,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"0","usd":25,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":64000,"usd":25,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":0,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":25,"take_pct":-1,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"long","price":"1","usd":25,"stop_pct":0,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            r#"{"core":3,"market":"BTCUSDT","side":"sell","price":"1","usd":25,"intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/order",
            format!(
                r#"{{"core":3,"market":"{long_market}","side":"long","price":"1","usd":25,"intent":"tap-0001"}}"#
            ),
        ),
        (
            "/api/chart/move",
            r#"{"core":3,"uid":7,"phase":"BuySet","line":"buy","price":"1","intent":"tap-0001"}"#
                .to_string(),
        ),
        (
            "/api/chart/move",
            r#"{"core":3,"uid":"7","phase":"BuySet","line":"entry","price":"1","intent":"tap-0001"}"#
                .to_string(),
        ),
        (
            "/api/chart/move",
            r#"{"core":3,"uid":"7","phase":"BuySet","price":"1","intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/move",
            r#"{"core":3,"uid":"7","line":"buy","price":"1","intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/take",
            r#"{"core":3,"market":"","price":"1","intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/chart/join",
            r#"{"core":3,"market":"BTCUSDT","side":"long"}"#.to_string(),
        ),
        (
            "/api/chart/join",
            r#"{"core":3,"market":"BTCUSDT","intent":"tap-0005"}"#.to_string(),
        ),
        (
            "/api/chart/join",
            r#"{"core":3,"market":"BTCUSDT","side":"buy","intent":"tap-0005"}"#.to_string(),
        ),
        (
            "/api/chart/leverage",
            r#"{"core":3,"market":"BTCUSDT","leverage":"10","intent":"tap-0001"}"#.to_string(),
        ),
        (
            "/api/markets/search",
            r#"{"core":3,"query":"   "}"#.to_string(),
        ),
        (
            "/api/chart/market",
            r#"{"core":3,"market":"BTCUSDT","tf":"1m"}"#.to_string(),
        ),
    ];
    for (path, body) in bad {
        let (status, text) = post(&app, path, Some(&fresh), &body);
        assert_eq!(
            (status, error_code(&text)),
            (400, Some("json")),
            "{path} {body}"
        );
    }
    assert!(
        events.try_recv().is_err(),
        "a malformed chart body reached the consumer"
    );
    // A missing launch is refused before the body is read, like every other route.
    assert_eq!(
        post(&app, CHART_WRITES[0].0, None, CHART_WRITES[0].1).0,
        401
    );
}

/// The chart's reads reach the consumer with the market and the trimmed query, and a write's
/// answer leaves the older routes' JSON alone: `refusal` and `sent` appear only when set.
///
/// Mutation: drop `skip_serializing_if` on the two new fields. Every Cancel and Panic answer then
/// grows two `null` keys the deployed page never asked for.
#[test]
fn chart_reads_route_and_command_results_stay_compact() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    let (status, body) = post(
        &app,
        "/api/chart/market",
        Some(&fresh),
        r#"{"core":3,"market":"ETHUSDT"}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"coin\":\"ETHUSDT\""), "{body}");
    let (status, body) = post(
        &app,
        "/api/markets/search",
        Some(&fresh),
        r#"{"core":3,"query":"  eth "}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"market\":\"eth\""), "{body}");
    let plain = serde_json::to_string(&super::dto::CommandResultDto {
        ok: true,
        ..Default::default()
    })
    .expect("serializes");
    assert_eq!(plain, r#"{"ok":true,"armed":null,"error":null}"#);
    let refused = serde_json::to_string(&super::dto::CommandResultDto {
        ok: false,
        error: Some(super::dto::CommandErrorDto::Refused),
        refusal: Some(super::dto::TradeRefusalDto::BelowMinimum),
        ..Default::default()
    })
    .expect("serializes");
    assert_eq!(
        refused,
        r#"{"ok":false,"armed":null,"error":"refused","refusal":"below_minimum"}"#
    );
}

/// `POST /api/chart/intent` answers `done` with the stored result or `absent`, refuses a malformed
/// intent before dispatch, and is POST-only. A chart read's route-level miss is
/// `404 {"error":"market_unavailable"}`, while an unknown route keeps `404 {"error":"not_found"}`
/// exactly as every older host sends it — so a page can tell "no such market here" from "this host
/// has no such route".
///
/// Mutation: map `MarketUnavailable` to `not_found`, or answer an unknown route with
/// `market_unavailable`. The page then reads an old host as a missing market, or the reverse.
#[test]
fn intent_read_and_the_two_not_found_shapes() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    let (status, body) = post(
        &app,
        "/api/chart/intent",
        Some(&fresh),
        r#"{"intent":"tap-0001"}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        r#"{"state":"done","result":{"ok":true,"armed":null,"error":null}}"#
    );
    let (status, body) = post(
        &app,
        "/api/chart/intent",
        Some(&fresh),
        r#"{"intent":"tap-gone"}"#,
    );
    assert_eq!(
        (status, body.as_str()),
        (200, r#"{"state":"absent","result":null}"#)
    );
    for bad in [
        r#"{"intent":"short"}"#,
        r#"{}"#,
        r#"{"intent":"tap-0001","x":1}"#,
    ] {
        assert_eq!(
            post(&app, "/api/chart/intent", Some(&fresh), bad).0,
            400,
            "{bad}"
        );
    }
    assert_eq!(get(&app, "/api/chart/intent").0, 405);
    assert_eq!(
        super::api_route_label("/api/chart/intent"),
        Some("/api/chart/intent")
    );

    let (status, body) = post(
        &app,
        "/api/chart/market",
        Some(&fresh),
        r#"{"core":3,"market":"GONEUSDT"}"#,
    );
    assert_eq!(
        (status, body.as_str()),
        (404, r#"{"error":"market_unavailable"}"#)
    );
    let (status, body) = post(&app, "/api/chart/nosuch", Some(&fresh), "{}");
    assert_eq!((status, body.as_str()), (404, r#"{"error":"not_found"}"#));
}

/// `POST /api/coin/ticks` takes the optional `session_from_ms` (an older page omits it) and
/// carries it to the consumer; a negative one is refused like a negative cursor.
///
/// Mutation: drop the field from the body. Every chart from the new page then gets `400 json`.
#[test]
fn coin_ticks_take_an_optional_session_start() {
    let (app, events) = handler_quiet();
    let fresh = signed_at(stable_unix_now());
    for (body, want) in [
        (
            r#"{"core":1,"market":"BTCUSDT","tf":"1m","since_ms":null}"#,
            None,
        ),
        (
            r#"{"core":1,"market":"BTCUSDT","tf":"1m","since_ms":null,"session_from_ms":1700000000000}"#,
            Some(1_700_000_000_000),
        ),
    ] {
        let handle = {
            let app = app.clone();
            let fresh = fresh.clone();
            let body = body.to_string();
            thread::spawn(move || {
                let request = Request::builder()
                    .method(Method::POST)
                    .uri("http://127.0.0.1/api/coin/ticks")
                    .header("host", "127.0.0.1")
                    .header("content-type", "application/json")
                    .header("x-telegram-init-data", fresh)
                    .body(Body::from(body.into_bytes()))
                    .expect("valid request");
                let _ = app.handle(request);
            })
        };
        match events
            .recv_timeout(Duration::from_secs(5))
            .expect("an event")
        {
            MiniAppApiRequest::CoinTicks {
                session_from_ms,
                reply,
                ..
            } => {
                assert_eq!(session_from_ms, want, "{body}");
                let _ = reply.send(Err(MiniAppApiError::Rejected));
            }
            _ => panic!("another event"),
        }
        handle.join().expect("handler thread");
    }
    let negative =
        r#"{"core":1,"market":"BTCUSDT","tf":"1m","since_ms":null,"session_from_ms":-1}"#;
    assert_eq!(post(&app, "/api/coin/ticks", Some(&fresh), negative).0, 400);
}

/// Every chart read the listener answers offers its live channel (`"stream":true`), whatever the
/// consumer put in the reply; an older host's reply has no such key, so its page keeps polling.
///
/// Mutation: drop the listener's `offer` from the coin ticks route. The page would never open the
/// socket and the tape would stay on the poll's batches.
#[test]
fn coin_ticks_reply_offers_the_live_channel() {
    let app = handler_with_acceptor();
    let fresh = signed_at(stable_unix_now());
    let (status, body) = post(
        &app,
        "/api/coin/ticks",
        Some(&fresh),
        r#"{"core":1,"market":"BTCUSDT","tf":"ticks","since_ms":null}"#,
    );
    assert_eq!(status, 200, "{body}");
    let value: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(value["stream"], serde_json::Value::Bool(true), "{body}");
    let bare = serde_json::to_value(super::dto::CoinTicksDto::default()).expect("JSON");
    assert!(bare.get("stream").is_none(), "{bare}");
}

/// `POST /api/coin/history` accepts a market with an optional timeframe and boundary pair and
/// is POST-only and logged under its own route like every chart read.
///
/// Mutation: drop the route arm. Every tick chart then gets `404` and draws no minute history;
/// accept an unknown field, and a page bug sending one is answered instead of refused.
#[test]
fn coin_history_takes_an_optional_candle_page() {
    let (app, events) = handler_quiet();
    let fresh = signed_at(stable_unix_now());
    for (body, expected) in [
        (r#"{"core":7,"market":"BTCUSDT"}"#, None),
        (
            r#"{"core":7,"market":"BTCUSDT","tf":"5m","before_ms":900000}"#,
            Some((super::dto::CoinTfDto::M5, 900000)),
        ),
    ] {
        let handle = {
            let app = app.clone();
            let fresh = fresh.clone();
            thread::spawn(move || {
                let request = Request::builder()
                    .method(Method::POST)
                    .uri("http://127.0.0.1/api/coin/history")
                    .header("host", "127.0.0.1")
                    .header("content-type", "application/json")
                    .header("x-telegram-init-data", fresh)
                    .body(Body::from(body.as_bytes().to_vec()))
                    .expect("valid request");
                app.handle(request).status().as_u16()
            })
        };
        match events
            .recv_timeout(Duration::from_secs(5))
            .expect("an event")
        {
            MiniAppApiRequest::CoinHistory {
                core,
                market,
                page,
                reply,
                ..
            } => {
                assert_eq!(page, expected);
                assert_eq!((core, market.as_str()), (7, "BTCUSDT"));
                let _ = reply.send(Ok(super::dto::CoinHistoryDto::default()));
            }
            _ => panic!("another event"),
        }
        assert_eq!(handle.join().expect("handler thread"), 200);
    }
    for body in [
        r#"{"core":7,"market":"BTCUSDT","tf":"1m"}"#,
        r#"{"core":7,"market":"BTCUSDT","tf":"ticks","before_ms":5}"#,
        r#"{"core":7,"market":"BTCUSDT","tf":"1m","before_ms":-1}"#,
        r#"{"core":7,"market":"BTCUSDT","before_ms":900000}"#,
        r#"{"core":7,"market":"BTCUSDT","unknown":true}"#,
        r#"{"core":7,"market":""}"#,
        r#"{"core":7}"#,
    ] {
        assert_eq!(
            post(&app, "/api/coin/history", Some(&fresh), body).0,
            400,
            "{body}"
        );
    }
    assert_eq!(
        super::api_route_label("/api/coin/history"),
        Some("/api/coin/history")
    );
    assert_eq!(get(&app, "/api/coin/history").0, 405);
}

/// The editor's id list and save body are bounded before anything reaches the consumer.
///
/// Mutation: drop the duplicate check (a group save would name one strategy twice, sending its
/// edit twice), the cap (a body past `MAX_STRATEGY_TARGETS` would reach the core), or the empty
/// checks. Oracle: the bounds written by hand from the route's contract.
#[test]
fn strategy_editor_bodies_are_bounded() {
    let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        super::strategy_ids(&ids(&["18446744073709551615", "7"])),
        Some(vec![u64::MAX, 7])
    );
    assert_eq!(super::strategy_ids(&[]), None);
    assert_eq!(super::strategy_ids(&ids(&["7", "7"])), None);
    assert_eq!(super::strategy_ids(&ids(&["7.0"])), None);
    let many: Vec<String> = (0..=super::dto::MAX_STRATEGY_TARGETS)
        .map(|i| i.to_string())
        .collect();
    assert_eq!(super::strategy_ids(&many), None);
    assert_eq!(
        super::strategy_ids(&many[..super::dto::MAX_STRATEGY_TARGETS]).map(|v| v.len()),
        Some(super::dto::MAX_STRATEGY_TARGETS)
    );

    let body = |value: serde_json::Value| {
        super::strategy_edit_parts(serde_json::from_value(value).expect("a body"))
    };
    let (targets, fields) = body(serde_json::json!({
        "core": 1,
        "targets": [{"id": "7", "revision": 1765400000000_i64}],
        "fields": {"OrderSize": "25"}
    }))
    .expect("a valid save");
    assert_eq!(targets, vec![(7, 1_765_400_000_000)]);
    assert_eq!(fields, vec![("OrderSize".to_string(), "25".to_string())]);
    let target = serde_json::json!({"id": "7", "revision": 1});
    assert!(
        body(serde_json::json!({"core": 1, "targets": [target, target], "fields": {"A": "1"}}))
            .is_none()
    );
    assert!(body(serde_json::json!({"core": 1, "targets": [], "fields": {"A": "1"}})).is_none());
    assert!(body(serde_json::json!({"core": 1, "targets": [target], "fields": {}})).is_none());
    let long = "N".repeat(super::MAX_FIELD_NAME_BYTES + 1);
    let mut long_fields = serde_json::Map::new();
    long_fields.insert(long, "1".into());
    assert!(
        body(serde_json::json!({"core": 1, "targets": [target], "fields": long_fields})).is_none()
    );
    // A JSON number for the id is refused: it may already have been rounded.
    assert!(
        serde_json::from_value::<super::StrategyEditBody>(serde_json::json!({
            "core": 1, "targets": [{"id": 7, "revision": 1}], "fields": {"A": "1"}
        }))
        .is_err()
    );
}
