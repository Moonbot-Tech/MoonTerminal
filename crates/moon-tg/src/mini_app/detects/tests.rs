//! Regressions for the Mini App's Detects feed: the terminal's admission rule over the store's
//! own ring, the card fields the page is built against, and one live drive over a synthetic core.

use moon_core::config::BadgesConfig;
use moon_core::feed::{DetectRow, FeedMsg};
use moon_core::session::CoreStore;
use moon_core::telegram::web::dto::DetectDto;

use super::detect_cards;

/// Fixed host clock for the rule tests, Unix milliseconds.
const NOW: i64 = 10_000_000;

/// One detect row the way the live feed builds it: a sounding strategy detect with a minute of
/// `KeepAlert`, received `ago_s` seconds before [`NOW`].
fn row(market: &str, ago_s: i64, msg: &str) -> DetectRow {
    DetectRow {
        seq: 0,
        market: market.into(),
        time_ms: (NOW - ago_s * 1000) as f64,
        sound_alert: true,
        keep_alert_secs: 60,
        add_to_chart: 0,
        keep_in_chart_secs: 60,
        sound_name: None,
        is_alert: false,
        kind: 8,
        is_short: false,
        msg: msg.into(),
        strat_name: "UNIT_DELTA".into(),
        native: None,
    }
}

/// Two cores whose rings went through the store's real ingestion (numbering, ring order).
///
/// Core 1 carries every gate the feed applies; core 2 one card received at the same moment as
/// core 1's newest, to pin the tie order.
fn store() -> CoreStore {
    let mut store = CoreStore::default();
    store.ensure(1);
    store.ensure(2);
    let mut newest = row("XALPHAUSDT", 10, "new line");
    newest.is_short = true;
    // An older row of a market whose newest row the feed rejects must not stand in for it.
    let mut silent = row("XGAMMAUSDT", 5, "silent");
    silent.sound_alert = false;
    let mut routed = row("XDELTAUSDT", 20, "routed");
    routed.add_to_chart = 2;
    let mut short_lived = row("XEPSUSDT", 5, "expired");
    short_lived.keep_alert_secs = 1;
    // A drawn-figure alert firing: no strategy, so the figure duration decides its lifetime.
    let mut alert = row("XZETAUSDT", 29, "crossed");
    alert.sound_alert = false;
    alert.is_alert = true;
    alert.keep_alert_secs = 0;
    alert.kind = 22;
    alert.strat_name = String::new();
    let core1 = vec![
        row("XALPHAUSDT", 30, "old line"),
        newest,
        row("XBETAUSDT", 50, "beta"),
        row("XGAMMAUSDT", 40, "gamma passed"),
        silent,
        routed,
        short_lived,
        alert,
    ];
    store
        .core_mut(1)
        .expect("core 1")
        .apply(FeedMsg::Detects(core1));
    store
        .core_mut(2)
        .expect("core 2")
        .apply(FeedMsg::Detects(vec![row("XALPHAUSDT", 10, "other core")]));
    store
}

/// The cards of both cores for one switch position and badge set.
fn cards(store: &CoreStore, show: bool, badges: &BadgesConfig) -> Vec<DetectDto> {
    let names = [(1, "Core A"), (2, "Core B")];
    detect_cards(
        names.iter().map(|(id, name)| {
            let ring = store.core(*id).expect("core").detects.iter().map(|r| &**r);
            (*id, *name, ring)
        }),
        badges,
        |core, market| format!("{core}:{}", market.trim_end_matches("USDT")),
        show,
        30,
        NOW,
    )
}

/// Dropping the newest-per-market cut, the cut-before-eligibility order, the chart-routing switch,
/// the expiry, the figure-alert lifetime or the newest-first order each changes this list.
#[test]
fn cards_follow_the_terminal_feed_rule() {
    let store = store();
    let badges = BadgesConfig::default();
    let texts = |cards: &[DetectDto]| -> Vec<(String, String)> {
        cards
            .iter()
            .map(|card| (card.core_name.clone(), card.text.clone()))
            .collect()
    };
    let hidden = cards(&store, false, &badges);
    assert_eq!(
        texts(&hidden),
        [
            ("Core A", "new line"),
            ("Core B", "other core"),
            ("Core A", "crossed"),
            ("Core A", "beta"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    let shown = cards(&store, true, &badges);
    assert_eq!(
        texts(&shown),
        [
            ("Core A", "new line"),
            ("Core B", "other core"),
            ("Core A", "routed"),
            ("Core A", "crossed"),
            ("Core A", "beta"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    let alert = shown.iter().find(|card| card.is_alert).expect("alert card");
    assert_eq!(
        alert.ttl_ms, 30_000,
        "a figure alert lives the Alerts duration"
    );
    assert_eq!(alert.kind_label, "ALR");
    assert!(alert.strat_name.is_empty());
}

/// The fields the page reads: the store's sequence (not the feed's zero), the core as a decimal
/// string, the full market key the coin chart takes, the coin label, the times in milliseconds
/// and the configured badge — or none once the user switched that kind's badge off.
#[test]
fn a_card_carries_the_page_contract_fields() {
    let store = store();
    let mut badges = BadgesConfig::default();
    let newest = cards(&store, false, &badges).remove(0);
    assert_eq!(
        newest,
        DetectDto {
            core: "1".into(),
            core_name: "Core A".into(),
            seq: 2,
            market: "XALPHAUSDT".into(),
            coin: "1:XALPHA".into(),
            time_ms: NOW - 10_000,
            ttl_ms: 60_000,
            strat_name: "UNIT_DELTA".into(),
            kind: 8,
            kind_label: "DLT".into(),
            is_short: true,
            is_alert: false,
            add_to_chart: 0,
            text: "new line".into(),
        }
    );
    for entry in badges.entries.iter_mut().filter(|entry| entry.ordinal == 8) {
        entry.active = false;
    }
    assert_eq!(cards(&store, false, &badges)[0].kind_label, "");
}

/// A storm over more markets than the panel has seats answers only that many cards, the newest by
/// receipt time: without the cut the reply grows with every market, and with the cut before the
/// sort it would keep arbitrary rows instead of the newest.
#[test]
fn a_storm_answers_only_the_panels_seats_newest_first() {
    use moon_app::detects::FEED_SEATS;
    let extra = 5;
    let mut store = CoreStore::default();
    store.ensure(1);
    // Received oldest first, as the ring holds them; market `X<i>` is `i` seconds younger than
    // the first, so the newest are the highest numbers.
    let rows = (0..FEED_SEATS + extra)
        .map(|i| {
            let ago = (FEED_SEATS + extra - i) as i64;
            row(&format!("X{i}USDT"), ago, &format!("m{i}"))
        })
        .collect();
    store
        .core_mut(1)
        .expect("core 1")
        .apply(FeedMsg::Detects(rows));
    let cards = detect_cards(
        [(
            1,
            "Core A",
            store.core(1).expect("core").detects.iter().map(|r| &**r),
        )],
        &BadgesConfig::default(),
        |_, market| market.to_string(),
        false,
        30,
        NOW,
    );
    assert_eq!(cards.len(), FEED_SEATS);
    assert_eq!(cards[0].text, format!("m{}", FEED_SEATS + extra - 1));
    assert_eq!(cards[FEED_SEATS - 1].text, format!("m{extra}"));
}

/// End to end over a running session: a synthetic core's detects reach the store through the
/// feed and the drain, `POST /api/detects`' request is answered by the Mini App dispatcher with
/// the core's card, and that card's market opens the live coin chart although the core holds no
/// order on it.
///
/// The synthetic core sends its sounding detects only with `MOON_SYNTH_CORE_STATE=1` in the
/// environment, which a test must not set for its neighbours:
/// `MOON_SYNTH_CORE_STATE=1 cargo test -p moon-tg detects_route_live -- --ignored`.
#[test]
#[ignore = "drives a synthetic core; needs MOON_SYNTH_CORE_STATE=1"]
fn detects_route_live_over_a_synthetic_core() {
    use moon_core::telegram::web::dto::{ChartStateDto, CoinTfDto, CoinTicksDto, DetectsDto};
    use moon_core::telegram::web::{MiniAppApiError, MiniAppApiRequest};
    use std::sync::mpsc::sync_channel;
    use std::time::{Duration, Instant};

    use crate::mini_app::tests::scale::ScaleHost;

    assert!(
        std::env::var("MOON_SYNTH_CORE_STATE").is_ok_and(|v| v != "0"),
        "run with MOON_SYNTH_CORE_STATE=1"
    );
    let server = moon_core::config::ServerConfig {
        id: 1,
        uid: 1,
        name: "Synthetic 1".into(),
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
    };
    let (wake, wakes) = moon_core::feed::feed_wake_pair();
    let mut host = ScaleHost::with_servers(vec![server], Some(wake));
    // The coin chart also reads the closed deals of its window from the report replica, as on a
    // station; start its writer so that file exists in the fixture's data root.
    let permit = moon_core::db::report_recovery::prepare().expect("replica lease");
    let _reports = moon_core::db::spawn_writer(permit).expect("report writer");
    let deadline = Instant::now() + Duration::from_secs(20);
    while host
        .session
        .store()
        .core(1)
        .is_none_or(|core| !core.detects.iter().any(|row| row.sound_alert))
    {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "no sounding detect reached the store");
        // The synthetic core streams its book many times a second, so a wake always comes.
        let _ = wakes.recv();
        wakes.clear();
        host.session.drain();
    }

    let (reply, answer) = sync_channel::<Result<DetectsDto, MiniAppApiError>>(1);
    crate::mini_app::dispatch(
        &mut host,
        MiniAppApiRequest::Detects {
            identity: identity(),
            chat_id: 7,
            show_add_to_chart: false,
            reply,
        },
    );
    let dto = answer
        .try_recv()
        .expect("answered")
        .expect("owner may read");
    println!(
        "[live] run={} now_ms={} cards={:#?}",
        dto.run, dto.now_ms, dto.detects
    );
    let card = dto.detects.first().expect("one card");
    assert_eq!(
        (card.core.as_str(), card.core_name.as_str()),
        ("1", "Synthetic 1")
    );
    assert!(card.seq > 0 && card.ttl_ms > 0 && !card.text.is_empty());
    assert!(
        dto.detects
            .iter()
            .all(|c| c.time_ms + c.ttl_ms > dto.now_ms)
    );

    // The chart of a market of this core that carries no order: the route must not refuse it.
    let core = host.session.store().core(1).expect("core 1");
    let free = core
        .detects
        .iter()
        .map(|row| row.market.clone())
        .find(|market| !core.orders.iter().any(|row| &row.market == market))
        .expect("a detected market without an order");
    let (reply, answer) = sync_channel::<Result<CoinTicksDto, MiniAppApiError>>(1);
    crate::mini_app::dispatch(
        &mut host,
        MiniAppApiRequest::CoinTicks {
            identity: identity(),
            chat_id: 7,
            core: 1,
            market: free.clone(),
            tf: CoinTfDto::Ticks,
            since_ms: None,
            session_from_ms: None,
            reply,
        },
    );
    let job = host
        .job
        .take()
        .expect("the chart read runs off the owner thread");
    let finish = job();
    finish(&mut host);
    let chart = answer.try_recv().expect("answered").expect("chart allowed");
    println!(
        "[live] coin {free}: state={:?} ticks={} mark={}",
        chart.state,
        chart.ticks.len(),
        chart.mark_price
    );
    assert_ne!(chart.state, ChartStateDto::Error);
}

/// Synthetic verified identity; the dispatcher reads only the chat id.
fn identity() -> moon_core::telegram::init_data::SignedInitData {
    moon_core::telegram::init_data::SignedInitData {
        auth_date: 1,
        user: moon_core::telegram::init_data::SignedUser {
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
