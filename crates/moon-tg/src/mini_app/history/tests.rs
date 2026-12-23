use super::*;

/// Midnight UTC on some day, and 25 s into the 02:00 minute two hours later.
const FROM: i64 = 1_700_006_400_000;
const NOW: i64 = FROM + 120 * HISTORY_TF_MS + 25_000;

fn bar(t: i64) -> [f64; 6] {
    [t as f64, 1.0, 1.0, 1.0, 1.0, 5.0]
}

/// Minute-history fixtures use a fixed start so the moving quarter-hour end is tested alone.
fn fixed_start(now: i64) -> HistoryWindow {
    HistoryWindow {
        from: FROM,
        ..history_window(now, None)
    }
}

/// A day page must meet its successor exactly, including the last millisecond before it.
#[test]
fn older_pages_are_aligned_exclusive_and_keep_real_time_retention() {
    for (tf, width, count) in [
        (CoinTfDto::M1, 60_000, 1440),
        (CoinTfDto::M5, 300_000, 288),
        (CoinTfDto::M15, 900_000, 96),
    ] {
        let page = history_window(NOW, Some((tf, FROM + 123)));
        assert_eq!((page.from, page.end), (FROM - 86_400_000, FROM - 1));
        assert_eq!(page.width, width);
        assert_eq!((page.end - page.from + 1) / page.width, count);
        let fill = missing_head(&[], page, 0).expect("empty page");
        assert_eq!(fill.to_ms, FROM);
        assert_eq!(
            history_window(NOW, Some((tf, page.from))).end + 1,
            page.from
        );
        let venue = FakeVenue::default();
        let old = history_window(NOW, Some((tf, FROM - 40 * 86_400_000)));
        let answer = compose(Some(&venue), Vec::new, old);
        assert_eq!(answer.now_ms, NOW);
        assert!(answer.exhausted);
        assert!(!compose(None, Vec::new, page).exhausted);
        assert!(venue.asked.borrow().is_empty());
    }
}

/// Breakage: dropping the head check asks the venue again for a window the host already holds,
/// every minute the chart is open.
#[test]
fn a_series_from_the_window_start_asks_nothing() {
    let candles = [bar(FROM), bar(FROM + HISTORY_TF_MS)];
    assert_eq!(
        missing_head(&candles, history_window(NOW, None), FROM),
        None
    );
}

/// Breakage: asking up to `now` instead of the forming minute's open asks for a bar that is not
/// history yet, which the venue answers with a partial candle the cache then keeps.
#[test]
fn an_empty_series_asks_every_closed_minute_of_the_window() {
    let window = missing_head(&[], fixed_start(NOW), FROM).expect("the whole window is missing");
    assert_eq!(window.kind_min, 1);
    assert_eq!(window.from_ms, FROM);
    assert_eq!(window.to_ms, FROM + 120 * HISTORY_TF_MS);
    assert_eq!(window.min_ms, HISTORY_TF_MS);
}

/// Breakage: ending an empty series' window at the last closed minute makes every minute of an
/// untraded pair a fresh one-minute request, since the venue's memo has not seen it yet.
#[test]
fn an_empty_series_holds_its_window_end_for_a_quarter_hour() {
    for later in [0, 7, 14] {
        let now = NOW + later * HISTORY_TF_MS;
        let window =
            missing_head(&[], fixed_start(now), FROM).expect("the whole window is missing");
        assert_eq!(
            window.to_ms,
            FROM + 120 * HISTORY_TF_MS,
            "{later} min later"
        );
    }
    let next = missing_head(&[], fixed_start(NOW + 15 * HISTORY_TF_MS), FROM).expect("missing");
    assert_eq!(next.to_ms, FROM + 135 * HISTORY_TF_MS);
}

/// Breakage: a window that runs past the first held candle overlaps what the host's own prints
/// already built.
#[test]
fn a_late_series_asks_only_the_minutes_before_its_first_candle() {
    let first = FROM + 90 * HISTORY_TF_MS;
    let window = missing_head(
        &[bar(first), bar(first + HISTORY_TF_MS)],
        fixed_start(NOW),
        FROM,
    )
    .expect("the head is missing");
    assert_eq!((window.from_ms, window.to_ms), (FROM, first));
}

/// Breakage: treating a quiet minute inside the series as a hole turns every illiquid pair into
/// a request a minute.
#[test]
fn a_quiet_minute_inside_the_series_is_not_asked_for() {
    let candles = [bar(FROM), bar(FROM + 5 * HISTORY_TF_MS)];
    assert_eq!(
        missing_head(&candles, history_window(NOW, None), FROM),
        None
    );
}

/// Breakage: only the forming minute held (a pair whose tape just began) must still ask for the
/// closed minutes before it, not stop at the forming bar.
#[test]
fn only_the_forming_minute_asks_the_closed_ones_before_it() {
    let forming = NOW.div_euclid(HISTORY_TF_MS) * HISTORY_TF_MS;
    let window =
        missing_head(&[bar(forming)], fixed_start(NOW), FROM).expect("the head is missing");
    assert_eq!((window.from_ms, window.to_ms), (FROM, forming));
}

/// A venue that records what it is asked: `busy` answers `fetching`, `room` the disk check.
#[derive(Default)]
struct FakeVenue {
    busy: std::cell::Cell<bool>,
    full: bool,
    asked: std::cell::RefCell<Vec<FillWindow>>,
    /// The venue picks a window up at once: `fetching` is true right after an ask.
    takes: bool,
}

impl TopUp for FakeVenue {
    fn fetching(&self) -> bool {
        self.busy.get()
    }

    fn room(&self, _bytes: u64) -> bool {
        !self.full
    }

    fn ask(&self, window: FillWindow) {
        self.asked.borrow_mut().push(window);
        if self.takes {
            self.busy.set(true);
        }
    }
}

/// The whole window from the cache, as it reads once the venue's bars landed.
fn landed(now: i64) -> Vec<[f64; 6]> {
    let (from, _) = coin_candle_window(CoinTfDto::M1, now);
    (0..120).map(|i| bar(from + i * HISTORY_TF_MS)).collect()
}

/// Breakage: a read that never asks the venue (the ask dropped) leaves a fresh pair's history
/// starting at its recorder lease, the defect this fixes; the station's wiring of the lent cache
/// is pinned by `station_contract.rs`.
/// Then, once the bars landed, a chart open for minutes asks nothing more: one fill per chart.
#[test]
fn a_fresh_pair_asks_the_venue_once_and_never_again_once_filled() {
    let venue = FakeVenue {
        takes: true,
        ..FakeVenue::default()
    };
    let (from, _) = coin_candle_window(CoinTfDto::M1, NOW);
    let first = compose(Some(&venue), Vec::new, history_window(NOW, None));
    assert!(first.pending, "the page must ask again shortly");
    assert_eq!(venue.asked.borrow().len(), 1);
    assert_eq!(venue.asked.borrow()[0].from_ms, from);
    venue.busy.set(false);
    for minute in 0..30 {
        let now = NOW + minute * HISTORY_TF_MS;
        let answer = compose(Some(&venue), || landed(now), history_window(now, None));
        assert_eq!(answer.candles.len(), 120);
        assert!(!answer.pending);
    }
    assert_eq!(
        venue.asked.borrow().len(),
        1,
        "a filled chart asks the venue again"
    );
}

/// Breakage: asking while a window is in flight adds a request per page read on top of
/// `kline_fill`'s own retries — every 3 s for the up-to-six minutes a failing window waits out.
#[test]
fn nothing_is_asked_while_a_window_is_in_flight() {
    let venue = FakeVenue::default();
    venue.busy.set(true);
    for _ in 0..100 {
        let answer = compose(Some(&venue), Vec::new, history_window(NOW, None));
        assert!(answer.pending);
    }
    assert!(venue.asked.borrow().is_empty());
}

/// Breakage: sampling `fetching` only after the read answers `pending: false` when the fill landed
/// between the two, and the page then waits a whole minute for bars already stored.
#[test]
fn a_fill_landing_during_the_read_still_answers_pending() {
    let venue = FakeVenue::default();
    venue.busy.set(true);
    let answer = compose(
        Some(&venue),
        || {
            venue.busy.set(false);
            Vec::new()
        },
        history_window(NOW, None),
    );
    assert!(answer.pending);
}

/// Breakage: dropping the reserve check lets a chart fill a station's disk past what its tape and
/// archive keep free.
#[test]
fn a_full_disk_asks_nothing() {
    let venue = FakeVenue {
        full: true,
        ..FakeVenue::default()
    };
    let answer = compose(Some(&venue), Vec::new, history_window(NOW, None));
    assert!(!answer.pending);
    assert!(venue.asked.borrow().is_empty());
}

/// Breakage: a host with no candle cache at all must still answer the prints it holds.
#[test]
fn without_a_cache_the_held_prints_still_answer() {
    let answer = compose(None, || landed(NOW), history_window(NOW, None));
    assert_eq!(answer.candles.len(), 120);
    assert!(!answer.pending);
    assert_eq!(answer.tf_ms, HISTORY_TF_MS);
}

/// A host over a session on the bench's synthetic core, with the one job a handler spawned
/// kept instead of run, so a test sees whether the handler admitted a read at all.
struct CatalogHost {
    config: moon_core::config::AppConfig,
    session: moon_core::session::SessionManager,
    state: crate::TelegramState,
    job: Option<crate::Job>,
}

impl crate::TgHost for CatalogHost {
    fn kind(&self) -> crate::HostKind {
        crate::HostKind::Station
    }
    fn notifications_path(&self) -> std::path::PathBuf {
        std::path::PathBuf::from("notifications.json")
    }
    fn config(&self) -> &moon_core::config::AppConfig {
        &self.config
    }
    fn session(&self) -> &moon_core::session::SessionManager {
        &self.session
    }
    fn session_mut(&mut self) -> &mut moon_core::session::SessionManager {
        &mut self.session
    }
    fn state(&self) -> &crate::TelegramState {
        &self.state
    }
    fn state_mut(&mut self) -> &mut crate::TelegramState {
        &mut self.state
    }
    fn report_zone(&self) -> jiff::tz::TimeZone {
        jiff::tz::TimeZone::UTC
    }
    fn save_paired_chat(&mut self, _: i64) -> bool {
        unreachable!()
    }
    fn save_cleared_pairing(&mut self) -> bool {
        unreachable!()
    }
    fn save_bot_settings(&mut self, _: moon_core::config::telegram_menu::BotSettings) -> bool {
        unreachable!()
    }
    fn is_panic_armed(&self, _: u64, _: &str) -> bool {
        false
    }
    fn toggle_panic_sell(&mut self, _: u64, _: String) -> bool {
        unreachable!()
    }
    fn stop_desk(&mut self) -> moon_app::manual_trading::StopDesk<'_> {
        self.state.stop_desk(&self.session)
    }
    fn request_reconnect(&mut self, _: u64) {
        unreachable!()
    }
    fn spawn(&mut self, job: crate::Job) {
        assert!(self.job.is_none(), "one read per request");
        self.job = Some(job);
    }
    fn repaint(&mut self) {}
}

/// Ask `mini_coin_history` for `market` of core 1 as chat 7 and return what it answered at once.
fn ask_history(
    host: &mut CatalogHost,
    market: &str,
) -> Option<Result<moon_core::telegram::web::dto::CoinHistoryDto, MiniAppApiError>> {
    let (reply, answer) = std::sync::mpsc::sync_channel(1);
    mini_coin_history(host, 7, 1, market.to_string(), None, reply);
    answer.try_recv().ok()
}

/// The real handler over the bench's catalog (a synthetic core lists the sample markets): a
/// listed market is admitted (a read is queued, one slot taken, nothing answered yet), an unlisted
/// one is answered `MarketUnavailable` at once with no read queued and no slot taken, so nothing
/// of it can reach the venue gate or `kline_fill`'s memo, and a core the chat does not see is
/// still `NotFound`. The queued read is never run: it would ask a venue.
///
/// Breakage: dropping the catalog check lets every string the page sends become a venue request
/// and a memo key; checking after the admission slot lets garbage take the budget a real chart
/// needs; checking a spelling other than the catalog's refuses the page's own market and blanks
/// the tick chart's history.
///
/// Runs in a child process: the bench and the data root are process-wide `OnceLock`s.
#[test]
fn only_a_market_the_catalog_lists_is_admitted() {
    const CHILD: &str = "MOON_TG_HISTORY_CATALOG_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "mini_app::history::tests::only_a_market_the_catalog_lists_is_admitted",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("MOON_SYNTH_CORE_STATE", "1")
            .output()
            .expect("isolated catalog process");
        assert!(
            output.status.success(),
            "child failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
            "the exact child selector must execute the test"
        );
        return;
    }
    moon_core::fixture::prepare("chart-ace").expect("the committed bench fixture");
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
        market: "ACEUSDT".into(),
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
    let mut config = moon_core::config::AppConfig::headless(vec![server]);
    config.telegram.mini_app_enabled = true;
    config.telegram.owner_chat_id = Some(7);
    config.telegram.authorized_chat_ids = vec![7];
    let session = moon_core::session::SessionManager::start(&config, 0.0, None, None);
    let state = crate::TelegramState::new(&config.telegram, crate::HostKind::Station);
    let mut host = CatalogHost {
        config,
        session,
        state,
        job: None,
    };

    // The coordinator publishes the provider map after a session pass; a core the map does not
    // hold has no catalog to ask.
    host.session
        .market_source()
        .set_provider_map(&std::collections::HashMap::from([(1, 1)]));
    // Precondition: the bench's catalog is what the handler will read.
    assert!(
        host.session
            .market_source()
            .search_markets(1, "ACEUSDT", 5)
            .iter()
            .any(|name| name == "ACEUSDT"),
        "the bench catalog must list the sample market"
    );

    for market in ["NOSUCHMARKETUSDT", "ACE", "aceusdt", "ACEUSDT ", "A\u{0}B"] {
        let answer = ask_history(&mut host, market);
        assert_eq!(
            answer,
            Some(Err(MiniAppApiError::MarketUnavailable)),
            "{market:?}"
        );
        assert!(host.job.is_none(), "{market:?} queued a read");
        assert_eq!(host.state.mini_live_pending, 0, "{market:?} took a slot");
    }

    let unseen = {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        mini_coin_history(&mut host, 7, 99, "ACEUSDT".to_string(), None, reply);
        answer.try_recv().ok()
    };
    assert_eq!(unseen, Some(Err(MiniAppApiError::NotFound)));

    let listed = ask_history(&mut host, "ACEUSDT");
    assert!(listed.is_none(), "a listed market answers from the read");
    assert!(host.job.is_some(), "a listed market must queue its read");
    assert_eq!(host.state.mini_live_pending, 1);
}

/// A day the terminal was closed for most of must not stay blank after its first hours: nothing
/// else ever asks for that stretch.
///
/// Breakage: asking an older page for its head only.
#[test]
fn a_page_ending_in_a_hole_asks_for_the_rest_of_the_day() {
    let venue = FakeVenue {
        takes: true,
        ..FakeVenue::default()
    };
    let before = FROM - 5 * 86_400_000;
    let page = history_window(NOW, Some((CoinTfDto::M5, before)));
    let ran_until = page.from + 3 * 3_600_000;
    let held: Vec<_> = (0..36).map(|i| bar(page.from + i * 300_000)).collect();
    let answer = compose(Some(&venue), || held, page);
    assert!(
        answer.pending,
        "21 of 24 hours are missing and nothing was asked"
    );
    let asked = venue.asked.borrow();
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].from_ms, asked[0].to_ms), (ran_until, before));
    assert_eq!(asked[0].kind_min, 5);
}

/// The hours the terminal ran for may lie in the middle of the day, and 15-minute bars are built
/// from the five-minute rows the venue is asked for; a full page asks nothing.
///
/// Breakage: asking only one side of the held stretch, measuring holes at the row width instead of
/// the bar's (every 15-minute bar then leaves ten minutes "missing"), or reaching below the
/// retention floor.
#[test]
fn a_page_asks_one_window_over_all_its_holes() {
    const BAR: i64 = 900_000;
    let before = FROM - 5 * 86_400_000;
    let page = history_window(NOW, Some((CoinTfDto::M15, before)));
    let middle: Vec<_> = (40..52).map(|i| bar(page.from + i * BAR)).collect();
    let window = missing_window(&middle, page, 0).expect("both sides are missing");
    assert_eq!((window.from_ms, window.to_ms), (page.from, before));
    assert_eq!((window.kind_min, window.min_ms), (5, 300_000));
    let floor = page.from + 10 * BAR;
    let window = missing_window(&middle, page, floor).expect("both sides are missing");
    assert_eq!((window.from_ms, window.to_ms), (floor, before));

    let full: Vec<_> = (0..96).map(|i| bar(page.from + i * BAR)).collect();
    assert_eq!(missing_window(&full, page, 0), None);
}
