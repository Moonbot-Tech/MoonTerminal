//! Deterministic SYNTHETIC feed for render benchmarking, selected by a core's `synthetic` flag
//! (`MOON_CONFIG_PLAINTEXT_SYNTHETIC=1` turns a plaintext config's core into one).
//! It does NOT access the network: it sends Ready + Identity + AddToChart detects (which create
//! stress-window containers), plus fixed-frequency tick and order-book streams. The goal is an
//! identical reproducible load in native and Tauri builds for a fair CPU/GPU comparison.
//!
//! It also emits synthetic NEWS for its markets, which is the only way to drive the chart's news
//! marks (the gems on the plot's bottom edge and their Ctrl-hover card) without a live news
//! subscription: real news for a chosen coin inside the chart's visible window cannot be summoned
//! on demand. See `MOON_SYNTH_NEWS*` below.
//!
//! `MOON_SYNTH_STILL_AT_MS` holds the market still at one moment instead: no ticks, one order book
//! sent over and over, and the first news, all stamped with that moment. The same seed then gives
//! the same market however long a run lasts, which a capture run needs for its pictures to come out
//! the same.
//!
//! `MOON_SYNTH_ENTRY_CORRECTION_EVERY_SEC` sends a manual-entry price correction (MoonBot 7.73 N2)
//! that often, cycling through every shape a core can send (see `entry_correction_case`). It is the
//! only way to drive the chart's entry-range notice without placing a real order that hits an
//! exchange limit. Off unless set; a still market sends none.
//!
//! `MOON_SYNTH_LINUX_UPDATE=<phase>` (with `MOON_SYNTH_CORE_STATE`) reports a VPS Ubuntu status in
//! that phase — `idle`, `preparing`, `installing`, `failed`, `done`… — so the Core Status Linux row
//! can be shot without a real host. Nothing answers its buttons.
//!
//! `MOON_SYNTH_CORE_UPDATE=<stage>` (with `MOON_SYNTH_CORE_STATE`) makes the core report 7.73 N6, so
//! the update queue sends it the addressed request, and answers that request with a UID and the
//! named stage — `downloading`, `preparing`, `closing`, `ready` (the package-ready answer), `failed`
//! (the stage, with a reason) or `refused` (the answer, with a reason). The core never actually
//! leaves, so a stage that waits on it ends in the queue's own timeout.
//!
//! `MOON_SYNTH_TEST_BUILD=<state>` (with `MOON_SYNTH_CORE_STATE`) reports a latest-test-build
//! discovery (MoonBot 7.73 N8) — `ready` (7.73 N9), `checking`, `failed` (keeping 7.73 N9) or
//! `none` — so the named-update prompts' test-build button can be shot without a real N8 core. A
//! check asked for from there is answered with `checking` and nothing after it.
//!
//! `MOON_SYNTH_STREAMER=<common|custom>` (with `MOON_SYNTH_CORE_STATE`) reports a Moon Streamer
//! state with that source, reception off and distribution on, so the block of the core settings
//! can be shot without a licensed core; `MOON_SYNTH_LINUX_UPDATE` beside it makes the core a Linux
//! one.
//!
//! `MOON_SYNTH_COMPACT` reports every synthetic core in extreme RAM savings mode, so the Compact
//! badge can be shot without a real Compact core.
//!
//! Under `--fixture triggers` each bench core reports the strategies the bench gives it and applies
//! a field edit sent from the Strategies window, confirming it as a live core would
//! (`strategy_core`), and hands over its strategy list on request. Those two, the addressed update
//! request and the test-build check above are the only commands a synthetic core answers.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

mod account;
mod recorded;
pub(crate) mod strategy_core;

use super::news::{NEWS_RING_CAP, NewsItem, NewsSnapshot};
use super::{
    ConnStatus, DetectRow, ExchangeId, FeedMsg, FeedTx, Level, MarketDirty, MarketDirtyFlags,
    OrderBook, Side, Tick,
};
use crate::config::ServerConfig;
use crate::market::SharedMarketStore;
use crate::util::now_unix_ms as now_ms;

/// Whether one synthetic-feed switch is set to anything but `0`.
///
/// Args:
///     k: Variable name.
///
/// Returns:
///     Whether the branch it selects is on.
fn env_flag(k: &str) -> bool {
    std::env::var(k).is_ok_and(|v| v != "0")
}

/// Whether `MOON_SYNTH_COMPACT` asks every synthetic core to report Compact mode.
///
/// One reader for both halves a synthetic run shows: the core's health report (the Compact badge
/// and the Assets note) and the sample Screener rows (`fixture::sample`), whose "72h" cell
/// explains a Compact core's short history.
pub(crate) fn compact_mode() -> bool {
    env_flag("MOON_SYNTH_COMPACT")
}

fn env_usize(k: &str, d: usize) -> usize {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(d)
}
/// Explicit market names from `MOON_SYNTH_MARKET_NAMES`, comma-separated.
///
/// Returns `None` when the variable is absent or holds nothing but separators, so the caller keeps
/// its generated `SYNTH0..N` names rather than starting a feed with zero markets.
fn named_markets() -> Option<Vec<String>> {
    let raw = std::env::var("MOON_SYNTH_MARKET_NAMES").ok()?;
    let names: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    (!names.is_empty()).then_some(names)
}

fn env_f64(k: &str, d: f64) -> f64 {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(d)
}

/// The venue name `MOON_SYNTH_VENUES` gives a core, empty when it gives none.
///
/// The variable reads `<uid>=<name>,<uid>=<name>`. Unset, every core stays in the shared unidentified
/// group, which is what a bench has always measured.
///
/// Args:
///     uid: The core's uid.
///
/// Returns:
///     The name, or an empty string.
fn venue_of(uid: u64) -> String {
    std::env::var("MOON_SYNTH_VENUES")
        .unwrap_or_default()
        .split(',')
        .find_map(|pair| {
            let (id, name) = pair.split_once('=')?;
            (id.trim().parse() == Ok(uid)).then(|| name.trim().to_string())
        })
        .unwrap_or_default()
}

/// Deterministic LCG matching the Tauri synthesizer to produce the same data stream.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// One order book of `depth` levels a side around `mid`, with random quantities.
fn random_book(mid: f64, depth: usize, book_step: f64, rng: &mut Lcg) -> OrderBook {
    let mut bids = Vec::with_capacity(depth);
    let mut asks = Vec::with_capacity(depth);
    for k in 0..depth {
        let off = (k as f64 + 1.0) * mid * book_step;
        bids.push(Level {
            price: (mid - off) as f32,
            qty: (rng.unit() * 10.0 + 1.0) as f32,
        });
        asks.push(Level {
            price: (mid + off) as f32,
            qty: (rng.unit() * 10.0 + 1.0) as f32,
        });
    }
    OrderBook { bids, asks }
}

/// The moment `MOON_SYNTH_STILL_AT_MS` holds the market at, in Unix milliseconds; `None` when unset.
fn still_at_from_env() -> Option<f64> {
    std::env::var("MOON_SYNTH_STILL_AT_MS")
        .ok()?
        .parse()
        .ok()
        .filter(|at: &f64| at.is_finite() && *at > 0.0)
}

/// Runs with the `feed::spawn` signature, like live::run but without network access or reports.
pub(crate) fn run(
    server: &ServerConfig,
    tx: &FeedTx,
    cmd_rx: &Receiver<crate::feed::QueuedCmd>,
    market_store: Option<&SharedMarketStore>,
) -> anyhow::Result<()> {
    run_from(server, tx, cmd_rx, market_store, still_at_from_env())
}

/// The feed itself.
///
/// Args:
///     server: The core being stood in for.
///     tx: The feed's channel to the terminal.
///     cmd_rx: Commands from the terminal; the feed ends when their sender goes away.
///     market_store: Where ticks and books are written.
///     still_at: The moment to hold the market still at (see the module's documentation), in Unix
///         milliseconds; `None` for the ordinary live stream.
///
/// Returns:
///     `Ok` once the terminal has gone away.
fn run_from(
    server: &ServerConfig,
    tx: &FeedTx,
    cmd_rx: &Receiver<crate::feed::QueuedCmd>,
    market_store: Option<&SharedMarketStore>,
    still_at: Option<f64>,
) -> anyhow::Result<()> {
    let stamp = || still_at.unwrap_or_else(now_ms);
    let still = still_at.is_some();
    let windows = env_usize("MOON_STRESS_WINDOWS", 10).max(1);
    let charts = env_usize("MOON_STRESS_CHARTS", 5).max(1);
    let n = env_usize("MOON_SYNTH_MARKETS", charts).max(1);
    let tps = env_f64("MOON_SYNTH_TPS", 50.0).max(0.1);
    let bookhz = env_f64("MOON_SYNTH_BOOKHZ", 20.0).max(0.1);
    let depth = env_usize("MOON_SYNTH_DEPTH", 50).max(1);
    // Spacing between order-book levels, as a fraction of price. The default 0.01% over 50 levels
    // spans half a percent, which on a chart scaled to a whole trading day is a line one pixel
    // wide; a bench that wants a book with visible extent raises it.
    let book_step = env_f64("MOON_SYNTH_BOOK_STEP_PCT", 0.01).max(0.0001) / 100.0;
    let seed = std::env::var("MOON_SYNTH_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1u64);

    // `MOON_SYNTH_MARKET_NAMES` names the markets explicitly instead of generating `SYNTH0..N`.
    // The fixture bench needs it: its candles and trades belong to one real market name, and a
    // chart opened on `SYNTH0` would find neither.
    let markets: Vec<String> =
        named_markets().unwrap_or_else(|| (0..n).map(|i| format!("SYNTH{i}")).collect());
    let n = markets.len();
    log::info!(
        "synth-фид: {windows} окон × {charts} панелей, {n} рынков, {tps} тик/с, {bookhz} стак/с"
    );

    let _ = tx.send(FeedMsg::Status(ConnStatus::Ready));
    // Synthetic exchange (code 200): the coordinator elects this core as its sole provider. Cores
    // given different venues are different exchanges to it, so each provides for itself; a synthetic
    // feed fills its own market store either way.
    let venue_name = venue_of(server.uid);
    // A named venue takes a code of its own: two cores on one code are one exchange to every list,
    // and the first name would stand for both. No caption is shown for a code no build knows but the
    // reported one, and no DEX is sent, or the caption would print the name twice.
    let code = if venue_name.is_empty() {
        200
    } else {
        200 + (server.uid % 50) as u8
    };
    let _ = tx.send(FeedMsg::Identity {
        id: ExchangeId::new(code),
        dex: String::new(),
        // No caption by default: the synthetic feed is not a venue, and naming it one would give it
        // a section of its own in every core list instead of the shared unidentified group. A
        // capture run asks for one, because that section is what a real core list looks like.
        reported: venue_name,
    });
    // Synthetic base currency is USDT, so group-local USD sizes convert at a one-to-one rate.
    let _ = tx.send(FeedMsg::CoreBase {
        base: "USDT".to_string(),
    });

    // Run state, so the terminal's core RUN controls have something to show on a synthetic core.
    // A real core reports these over `TRuntimeStateCommand` and `TStratRuntimeState`; without them
    // the whole control renders as "never reported" and the bench cannot exercise it at all.
    // `MOON_SYNTH_STOPPED` / `MOON_SYNTH_TRADING_OFF` select the other branch of each — a stopped
    // runtime (which is what puts the restart button on screen) and a stopped strategy engine.
    let _ = tx.send(FeedMsg::RuntimeState(crate::feed::RuntimeState {
        is_started: !env_flag("MOON_SYNTH_STOPPED"),
        auto_detect_active: true,
        prepared_release_version: None,
    }));
    // The build's optional commands, announced beside the run state exactly as `feed::live` sends
    // them beside every runtime report — after `Ready`, because the store forgets them on any other
    // status. The synthetic core stands in for a current core, so it claims both the N1 and the N2
    // commands; leaving them at the default would keep every control gated on them permanently
    // disabled on the bench, the fixture and the capture build, where nobody could drive or shoot
    // it. Claiming them sends nothing anywhere: the command drain below executes no order command, so a
    // forced cancellation is dropped exactly like an ordinary one and the order stays put.
    let _ = tx.send(FeedMsg::CoreFeatures(crate::feed::CoreFeatures {
        exchange_buys_cancel: true,
        force_cancel: true,
    }));
    let running = !env_flag("MOON_SYNTH_TRADING_OFF");
    let core_state = env_flag("MOON_SYNTH_CORE_STATE");
    // A bench that brings strategies of its own (`--fixture triggers`) reports them in place of a
    // recorded list, and answers their edits below; every other run is unchanged.
    let mut bench_strategies =
        crate::fixture::active().and_then(|fixture| fixture.strategy_core(server.uid));
    let strategy = if let Some(core) = &bench_strategies {
        log::info!(
            "synthetic feed: core {}, {} strategies from the bench",
            server.uid,
            core.rows().len()
        );
        core.send(running, tx)
    } else if core_state {
        // Sends the run state itself, after the strategies, with the ids it confirms running.
        recorded::send_core_state(server.uid, running, tx)
    } else {
        let _ = tx.send(FeedMsg::StrategiesRunning(running, None));
        (0, String::new())
    };
    if core_state {
        // The tick stream reads a non-positive start price as unset, and so does this.
        let price = Some(env_f64("MOON_SYNTH_START_PRICE", 0.0))
            .filter(|price| *price > 0.0)
            .unwrap_or(100.0);
        account::send_account_state(server.uid, &markets[0], price, &strategy, stamp(), tx);
    }

    // AddToChart: window w (1..=WINDOWS) receives CHARTS markets in the Chart{w} container.
    //
    // KeepInChart defaults to 0 here — "keep forever", see `DetectRow::keep_in_chart_ttl_ms` — so
    // the bench holds its panes for the whole run. It used to be a year in seconds: the same
    // eternity, but as a FINITE TTL, which meant no run ever reached the infinite-TTL branch. The
    // environment keeps the other branch (a finite TTL, so pruning and its timer) reachable too,
    // or runs would simply stop covering that one instead.
    // Clamped, not cast: `as u32` wraps, so a number past the type asks for one TTL and gets an
    // unrelated one — and a multiple of 2^32 wraps to 0, which here means "forever", the exact
    // opposite of the long finite TTL such a number asks for.
    let keep_in_chart = env_usize("MOON_SYNTH_KEEP_IN_CHART", 0).min(u32::MAX as usize) as u32;
    let mut dets = Vec::new();
    for w in 1..=windows {
        for m in 0..charts {
            dets.push(DetectRow {
                native: None,
                // Numbered by the store on arrival, never zero.
                seq: 0,
                market: markets[m % n].clone(),
                time_ms: stamp(),
                sound_alert: false,
                keep_alert_secs: 0,
                add_to_chart: w as u32,
                keep_in_chart_secs: keep_in_chart,
                sound_name: None,
                is_alert: false,
                kind: 0,
                is_short: false,
                // The synthetic feed drives AddToChart, not the detect captions: a fabricated line
                // on a fixture chart would be indistinguishable from a real one in a bench shot.
                msg: String::new(),
                strat_name: String::new(),
            });
        }
    }
    let _ = tx.send(FeedMsg::Detects(dets));
    // After the AddToChart rows: the store keeps the newest detect of a market for the chart's
    // caption, and those rows carry no text, so the other order would leave the caption blank.
    if core_state {
        let _ = tx.send(FeedMsg::Detects(account::detects(
            &markets[0],
            &strategy.1,
            stamp(),
        )));
    }

    // Synthetic news for the chart's news marks. `MOON_SYNTH_NEWS` is how many items exist at
    // startup (0 disables the whole news stream), spaced `MOON_SYNTH_NEWS_SPACING_SEC` apart going
    // back from now so several marks land inside the chart's default window; after that one new
    // item arrives every `MOON_SYNTH_NEWS_EVERY_SEC` so the live path (a mark appearing on a
    // running chart) is driveable too.
    let news_count = env_usize("MOON_SYNTH_NEWS", 4);
    let news_spacing_sec = env_f64("MOON_SYNTH_NEWS_SPACING_SEC", 90.0).max(1.0);
    let news_every = Duration::from_secs_f64(env_f64("MOON_SYNTH_NEWS_EVERY_SEC", 30.0).max(1.0));
    let mut news: Vec<NewsItem> = Vec::new();
    let mut news_seq = 0u64;
    if news_count > 0 {
        for k in (0..news_count).rev() {
            news.push(synth_news_item(
                &mut news_seq,
                &markets,
                stamp() as i64 - (k as f64 * news_spacing_sec * 1000.0) as i64,
            ));
        }
        let _ = tx.send(news_msg(&news));
    }
    let mut last_news = Instant::now();
    // Manual-entry price corrections (MoonBot 7.73 N2), the one way to drive the chart's notice
    // without placing a real order that hits an exchange limit. Off unless
    // `MOON_SYNTH_ENTRY_CORRECTION_EVERY_SEC` is set; each period sends the next case of
    // `entry_correction_case` for the first market.
    let correction_every = Some(env_f64("MOON_SYNTH_ENTRY_CORRECTION_EVERY_SEC", 0.0))
        .filter(|sec| *sec > 0.0)
        .map(|sec| Duration::from_secs_f64(sec.max(0.5)));
    let mut last_correction = Instant::now();
    let mut correction_case = 0u64;

    // `MOON_SYNTH_START_PRICE` anchors the whole stream — ticks, and through them the order book,
    // the ticker and the chart's price labels — at a given price instead of the default 100 per
    // market. The fixture bench needs it: its candles sit near 0.2, and a tick stream three orders
    // of magnitude above them drags the automatic Y fit and the header ticker with it, which on
    // screen looks exactly like "the chart is empty".
    let start_price = env_f64("MOON_SYNTH_START_PRICE", 0.0);
    let mut price: Vec<f64> = if start_price > 0.0 {
        vec![start_price; n]
    } else {
        (0..n).map(|i| 100.0 * (i as f64 + 1.0)).collect()
    };
    let mut rng = Lcg(seed);
    let tick_dt = Duration::from_secs_f64(1.0 / tps);
    let book_dt = Duration::from_secs_f64(1.0 / bookhz);
    let mut last_tick = Instant::now();
    let mut last_book = Instant::now();
    let mut last_health = Instant::now();
    let dense_history = crate::fixture::active().and_then(|fixture| fixture.dense_history());
    // The last book of each market. A still market keeps its first one and sends it for as long as
    // the run lasts: the store has a market only once a chart has opened it, and a book sent before
    // that lands nowhere. For the same reason a still market has no ticks: a single one would reach
    // a chart or not depending on when the chart opened, and sent again it would add up.
    let mut books: Vec<OrderBook> = Vec::with_capacity(n);

    loop {
        let mut commanded = false;
        loop {
            match cmd_rx.try_recv() {
                Ok(queued) => {
                    commanded = true;
                    if let Some(core) = bench_strategies.as_mut() {
                        core.answer(&queued.cmd, now_ms() as u64, tx);
                    }
                    if core_state {
                        account::answer_core_update(&queued.cmd, tx);
                        account::answer_test_build_check(&queued.cmd, tx);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        // No other command is executed — an order cancel, forced or not, included: the synthetic orders
        // are recorded snapshots, and the menu's toast says "sent", which stays true. A panel that
        // sent one shows "sent, waiting" until the core's next snapshot arrives; only the Telegram
        // page does, and it asks on opening.
        if core_state && commanded {
            account::send_telegram(tx);
        }
        // A live core reports its health on every ping, and the Core Status page ages the reading.
        if core_state && last_health.elapsed() >= Duration::from_secs(1) {
            last_health = Instant::now();
            account::send_health(server.uid, tx);
        }
        if dense_history.is_some_and(|history| {
            history
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .frozen()
        }) {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        if !still && last_tick.elapsed() >= tick_dt {
            last_tick = Instant::now();
            for (i, m) in markets.iter().enumerate() {
                if let Some(history) = dense_history {
                    price[i] = f64::from(
                        history
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .last_price(),
                    );
                } else {
                    price[i] *= 1.0 + (rng.unit() - 0.5) * 0.0004;
                }
                let side = if rng.unit() < 0.5 {
                    Side::Buy
                } else {
                    Side::Sell
                };
                let tick = Tick {
                    time_ms: now_ms(),
                    price: price[i] as f32,
                    qty: (rng.unit() * 10.0 + 0.25) as f32,
                    side,
                };
                if let Some(store) = market_store {
                    store
                        .write()
                        .expect("synthetic market store poisoned")
                        .apply_ticks(server.id, m, &[tick]);
                }
            }
            let dirty: Vec<MarketDirty> = markets
                .iter()
                .map(|m| MarketDirty::new(m.clone(), MarketDirtyFlags::HISTORY))
                .collect();
            if tx.send(FeedMsg::MarketDataChanged(dirty)).is_err() {
                return Ok(());
            }
        }
        if last_book.elapsed() >= book_dt {
            last_book = Instant::now();
            for (i, m) in markets.iter().enumerate() {
                if books.len() <= i {
                    books.push(random_book(price[i], depth, book_step, &mut rng));
                } else if !still {
                    books[i] = random_book(price[i], depth, book_step, &mut rng);
                }
                if let Some(store) = market_store {
                    store
                        .write()
                        .expect("synthetic market store poisoned")
                        .apply_book(server.id, m, &books[i]);
                }
            }
            let dirty: Vec<MarketDirty> = markets
                .iter()
                .map(|m| MarketDirty::new(m.clone(), MarketDirtyFlags::ORDERBOOK))
                .collect();
            if tx.send(FeedMsg::MarketDataChanged(dirty)).is_err() {
                return Ok(());
            }
        }
        if news_count > 0 && !still && last_news.elapsed() >= news_every {
            last_news = Instant::now();
            news.push(synth_news_item(&mut news_seq, &markets, now_ms() as i64));
            // The wire carries a ring, not a delta: keep the same cap the core's ring uses.
            if news.len() > NEWS_RING_CAP {
                news.drain(..news.len() - NEWS_RING_CAP);
            }
            if tx.send(news_msg(&news)).is_err() {
                return Ok(());
            }
        }
        if !still && correction_every.is_some_and(|every| last_correction.elapsed() >= every) {
            last_correction = Instant::now();
            let correction = entry_correction_case(correction_case, &markets[0], price[0]);
            correction_case += 1;
            if let Some(correction) = correction {
                log::info!("synth: entry price correction {correction:?}");
                if tx
                    .send(FeedMsg::EntryPriceCorrections(vec![correction]))
                    .is_err()
                {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The whole synthetic news ring as one wire message, with a small tag catalog to exercise the
/// tag filter. Sent on startup and again for every added item, because news travels as a ring.
fn news_msg(news: &[NewsItem]) -> FeedMsg {
    let catalog = if env_flag("MOON_SYNTH_CORE_STATE") {
        account::sample_news_tags()
    } else {
        vec!["synth".to_string(), "listing".to_string()]
    };
    FeedMsg::News(NewsSnapshot {
        items: news.to_vec(),
        catalog,
    })
}

/// One synthetic news item at `time_ms`, tagged with EVERY synthetic market's coin so any open
/// synthetic chart shows its mark. Bodies are long enough to exercise the hover card's wrapping.
fn synth_news_item(seq: &mut u64, markets: &[String], time_ms: i64) -> NewsItem {
    let id = *seq;
    *seq += 1;
    // A capture run photographs these for a public page, where a line saying what it is for would be
    // the one thing on screen no real core ever sends.
    let capture = env_flag("MOON_SYNTH_CORE_STATE");
    let (en, ru, tag) = if capture {
        account::sample_news(id)
    } else {
        (
            format!(
                "Synthetic news #{id}: an exchange announced a listing, a halt and a fee change in \
                 one paragraph, which is long on purpose so the chart's hover card has to wrap it."
            ),
            format!(
                "Синтетическая новость №{id}: биржа объявила листинг, остановку торгов и изменение \
                 комиссий одним абзацем — намеренно длинным, чтобы карточка на графике переносила текст."
            ),
            "synth".to_string(),
        )
    };
    NewsItem {
        id: format!("synth-{id}"),
        time_ms,
        recv_time_ms: Some(time_ms + 120),
        send_time_ms: Some(time_ms + 180),
        recv_terminal_ms: None,
        source: if capture { "Exchange" } else { "synth" }.to_string(),
        author: None,
        coins: markets.to_vec(),
        en,
        ru,
        es: String::new(),
        tags: vec![tag],
        is_original: true,
        no_translate: false,
    }
}

/// The market `entry_correction_case` names for the case no chart shows.
const UNCHARTED_MARKET: &str = "NOCHARTUSDT";

/// The `case`-th synthetic entry-price correction, cycling through every shape a core can send.
///
/// In order: both limits with the request above them, only an upper limit, only a lower limit with
/// the request below it, no limit at all (both zero on the wire), and a correction for a market no
/// synthetic chart shows. Prices sit a few tenths of a percent from `price`, so each one lands
/// inside the chart's default one-minute window.
///
/// Args:
///     case: The running number of the correction.
///     market: The market a chart shows.
///     price: That market's current price.
///
/// Returns:
///     The correction, built through the same constructor as a live core's; `None` while the
///     market has no usable price.
fn entry_correction_case(
    case: u64,
    market: &str,
    price: f64,
) -> Option<super::EntryPriceCorrection> {
    let (market, requested, min, max) = match case % 5 {
        0 => (market, 1.004, 0.997, 1.002),
        1 => (market, 1.004, 0.0, 1.002),
        2 => (market, 0.996, 0.998, 0.0),
        3 => (market, 1.004, 0.0, 0.0),
        _ => (UNCHARTED_MARKET, 1.004, 0.997, 1.002),
    };
    let at = |k: f64| if k > 0.0 { price * k } else { 0.0 };
    super::EntryPriceCorrection::from_wire(market, at(requested), at(min), at(max))
}

#[cfg(test)]
mod tests;
