//! Deterministic, in-memory scale fixtures for UI benchmarks.

use moon_core::config::{AppConfig, Secret, ServerConfig};
use moon_core::db::tuner::ticks::Deal;
use moon_core::db::{ChartTradeRecord, QuoteCurrency};
use moon_core::feed::{
    AssetRow, AssetsSnapshot, ConnStatus, DetectRow, FeedMsg, OrderRow, StrategyRow,
};
use moon_core::market::ChartCandle;
use moon_core::session::CoreStore;

/// Fixed minute-aligned origin for bars and the comparison clock of time-sensitive probes.
pub(crate) const EPOCH_MS: i64 = 1_700_000_040_000;

/// Keep the wall-clock key stable while GPUI advances its own timers and paints the probes.
#[cfg(test)]
#[must_use]
pub(crate) fn freeze_clock(elapsed_ms: i64) -> moon_core::util::time::FrozenClock {
    use std::time::{Duration, UNIX_EPOCH};

    let ms = u64::try_from(EPOCH_MS + elapsed_ms).expect("fixture time after the Unix epoch");
    moon_core::util::time::freeze_clock(Some(UNIX_EPOCH + Duration::from_millis(ms)))
}

/// The feed's strategy-kind ordinal for MoonShot.
const MOONSHOT_KIND: u8 = 6;

/// Use letter names for the first 26 cores and numeric names for the rest.
fn core_name(index: usize) -> String {
    if index < 26 {
        format!("CORE_{}", char::from(b'A' + index as u8))
    } else {
        format!("CORE_{}", index + 1)
    }
}

/// Assign unique synthetic coins within each generated sequence.
fn coin_name(index: usize) -> String {
    match index {
        0 => "XALPHA".into(),
        1 => "XBETA".into(),
        _ => format!("XA{}", index + 1),
    }
}

/// Name a strategy or group with a neutral numbered unit.
fn unit_name(index: usize) -> String {
    format!("UNIT_{:02}", index + 1)
}

/// Build one feed-backed store. Orders, assets, and detects are fleet totals distributed evenly.
/// Detects use the real per-core ring, so entries above its retention limit are evicted.
pub(crate) fn core_store(
    cores: usize,
    strategies_per_core: usize,
    orders: usize,
    assets: usize,
    detects: usize,
) -> CoreStore {
    let mut store = CoreStore::default();
    for index in 0..cores {
        let id = (index + 1) as u64;
        store.ensure(id);
        let core = store.core_mut(id).expect("the fixture core was inserted");
        let rows_here = |total| total / cores + usize::from(index < total % cores);

        core.apply(FeedMsg::Status(ConnStatus::Ready));
        let strategies: Vec<_> = (0..strategies_per_core).map(strategy_row).collect();
        let order_rows: Vec<_> = (0..rows_here(orders))
            .map(|row| order_row(row, &strategies))
            .collect();
        core.apply(FeedMsg::Strategies(strategies));
        core.apply(FeedMsg::Orders(order_rows.into()));
        let rows: Vec<_> = (0..rows_here(assets)).map(asset_row).collect();
        let markets = rows.iter().map(|row| row.market.clone()).collect();
        core.apply(FeedMsg::Assets(AssetsSnapshot {
            rows,
            markets: std::sync::Arc::new(markets),
            base_currency: "USDT".into(),
            ..AssetsSnapshot::default()
        }));
        let detects = (0..rows_here(detects)).map(detect_row).collect();
        core.apply(FeedMsg::Detects(detects));
    }
    store
}

/// A complete client snapshot for controls that also depend on the trading switches.
pub(crate) fn client_settings(enabled: bool, text: &str) -> moon_core::feed::ClientSettings {
    use moon_core::{config::TakeProfitMode, feed::ClientSettings};
    ClientSettings {
        take_profit_pct: 0.0,
        take_profit_main_pct: 0.0,
        take_profit_extended: false,
        take_profit_mode: TakeProfitMode::Normal,
        fixed_sell_mode: false,
        stop_loss_pct: 0.0,
        trailing_drop_pct: 0.0,
        use_global_take_profit: false,
        global_take_profit_pct: 0.0,
        panic_if_price_drop: false,
        emu_mode: false,
        buy_iceberg: false,
        sell_iceberg: false,
        sign_orders: false,
        use_stop_market: false,
        vol_drop_level: 0,
        use_blacklist: enabled,
        blacklist_text: text.to_string(),
        fixed_sell_pcts: [0.0; 6],
        fixed_sell_slot: 1,
        use_manual_strategy: false,
        manual_strategy_id: 0,
    }
}

/// Give the Strategies tree folder entries with stable ids.
pub(crate) fn strategy_row(index: usize) -> StrategyRow {
    StrategyRow {
        id: (index + 1) as u64,
        name: unit_name(index),
        kind: "MoonShot".into(),
        kind_ordinal: MOONSHOT_KIND,
        folder_path: unit_name(index / 10),
        last_edit_ms: 0,
        active: None,
        checked: index.is_multiple_of(2),
        is_short: false,
        fields: Vec::new(),
    }
}

/// Create a filled order and link it to a strategy when the core has one.
pub(crate) fn order_row(index: usize, strategies: &[StrategyRow]) -> OrderRow {
    let coin = coin_name(index);
    let market = format!("{coin}USDT");
    let price = 10.0 + (index.wrapping_mul(37) % 251) as f64 / 100.0;
    let strategy = (!strategies.is_empty()).then(|| &strategies[index % strategies.len()]);
    OrderRow {
        market_display: market.clone(),
        market,
        coin,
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
        buy_price: price,
        sell_price: price + 2.0,
        create_time_ms: (EPOCH_MS + index as i64) as f64,
        sell_create_time_ms: 0.0,
        entry_fill_time_ms: 0.0,
        exit_close_time_ms: 0.0,
        price: (price + 1.0) as f32,
        fill_pct: 100.0,
        strat: strategy.map_or_else(String::new, |row| row.kind.clone()),
        strat_name: strategy.map_or_else(String::new, |row| row.name.clone()),
        strat_id: strategy.map_or(0, |row| row.id),
        status: "BuyDone".into(),
        uid: (index + 1) as u64,
        target: ((index + 1) as u64).into(),
        emulator: index.is_multiple_of(2),
        job_is_done: false,
        pending: false,
        filled: true,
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

/// Build a spot holding above the minimum lot so the Assets filter keeps it.
fn asset_row(index: usize) -> AssetRow {
    let coin = coin_name(index);
    let qty = 1.0 + (index % 100) as f64;
    AssetRow {
        market: format!("{coin}USDT"),
        coin,
        quote: "USDT".into(),
        listed: 1,
        qty,
        qty_full: qty,
        price: 10.0,
        value_usdt: qty * 10.0,
        min_lot_usd: 5.0,
        is_quote_asset: false,
        pos_size: 0.0,
        hedge: None,
        leverage: 0,
        pnl_usdt: 0.0,
        pnl_live: false,
    }
}

/// Build a distinct market signal admitted by the Detects filter at the fixture epoch.
fn detect_row(index: usize) -> DetectRow {
    DetectRow {
        native: None,
        seq: 0,
        market: format!("{}USDT", coin_name(index)),
        time_ms: (EPOCH_MS + index as i64) as f64,
        sound_alert: true,
        keep_alert_secs: 60,
        add_to_chart: 0,
        keep_in_chart_secs: 60,
        sound_name: None,
        is_alert: false,
        kind: MOONSHOT_KIND,
        is_short: false,
        msg: String::new(),
        strat_name: unit_name(index),
    }
}

/// Build a file-free config with ids matching the store fixture and blank credentials.
pub(crate) fn app_config(cores: usize) -> AppConfig {
    app_config_with_groups(cores, |index| unit_name(index / 10))
}

/// Build config for a chosen group layout without reading persisted settings.
fn app_config_with_groups(cores: usize, group: impl Fn(usize) -> String) -> AppConfig {
    let servers = (0..cores)
        .map(|index| {
            let uid = (index + 1) as u64;
            ServerConfig {
                id: uid,
                uid,
                name: core_name(index),
                active: true,
                feed: Default::default(),
                key: Secret::new(""),
                replacement_key: None,
                endpoint_override: String::new(),
                endpoint_to_station: false,
                group: group(index),
                market: "XALPHAUSDT".into(),
                color: [1, 2, 3],
                synthetic: false,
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
        })
        .collect();
    AppConfig::headless(servers)
}

/// Build the tuner model's closed deals in ascending close order.
pub(crate) fn deals(n: usize) -> Vec<Deal> {
    (0..n)
        .map(|index| {
            let buy_ms = EPOCH_MS + index as i64 * 60_000;
            Deal {
                report_uid: index as i64 + 1,
                record_id: index as i64 + 1,
                core_uid: 1,
                core_name: core_name(0),
                strategy_id: 1,
                kind: "MoonShot".into(),
                coin: coin_name(index % 2),
                buy_ms,
                buy_set_ms: Some(buy_ms - 500),
                corridor: None,
                close_ms: buy_ms + 15_000,
                buy_price: 10.0,
                sell_price: 12.0,
                spent: 10.0,
                sizing: None,
                pnl_pct: false,
                is_short: false,
                sell_reason: "Sell Price".into(),
                fact_pnl: 2.0,
                profit: Some(2.0),
                deltas: Default::default(),
                delta_track: None,
                quotes: None,
                bars: None,
                tick: None,
                pre_spike_ask: None,
                archived_take: None,
                fact_modifier: None,
                entry_placed: None,
                hook_depth_pct: None,
                drops_detect: None,
                hook_stated_take_pct: None,
                strike_detect: None,
                step_lag_ms: 0.0,
                ticker_phase: None,
                round_trip_ms: None,
                leverage: None,
                stop_anchor: None,
                own_entry: None,
                gap: None,
            }
        })
        .collect()
}

/// Build recent-first report records on one market for chart and trade-window history.
pub(crate) fn history(n: usize) -> Vec<ChartTradeRecord> {
    (0..n)
        .rev()
        .map(|index| {
            let id = index as i64 + 1;
            let buy_ms = EPOCH_MS + index as i64 * 60_000;
            let close_ms = buy_ms + 15_000;
            ChartTradeRecord {
                record_id: id,
                core_uid: 1,
                coin: "XALPHA".into(),
                buy_date: buy_ms / 1000,
                close_date: close_ms / 1000,
                buy_ms: Some(buy_ms),
                close_ms: Some(close_ms),
                sell_set_date: 0,
                sell_set_ms: None,
                buy_set_ms: None,
                corridor: None,
                buy_price: 10.0,
                sell_price: 12.0,
                quantity: 1.0,
                is_short: false,
                emulator: false,
                // None, not a made-up name: these rows never came from a strategy store, and
                // the field's own documentation makes None a real state rather than a stand-in.
                // These are scale fixtures for benchmarks, so nothing here reads the name.
                strategy: None,
                profit: Some(2.0),
                profit_pct: Some(20.0),
                report_uid: Some(id),
                strategy_id: None,
                quote: Some(QuoteCurrency::usdt()),
            }
        })
        .collect()
}

/// Build ascending one-minute bars with varying price ranges, ready for the chart source.
pub(crate) fn candles(n: usize) -> Vec<ChartCandle> {
    (0..n)
        .map(|index| {
            let open = 10.0 + (index % 100) as f32 / 100.0;
            ChartCandle {
                t_open_ms: (EPOCH_MS + index as i64 * 60_000) as f64,
                open,
                high: open + 0.25,
                low: open - 0.25,
                close: open + 0.1,
                volume: 1.0,
                quote_volume: open,
            }
        })
        .collect()
}

/// Session metadata consumed by pure collectors when there are no live feed handles.
pub(crate) struct SessionInput {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) group: String,
}

/// Aligned inputs for panel builders that start at the session roster.
pub(crate) struct PanelFixture {
    pub(crate) sessions: Vec<SessionInput>,
    pub(crate) config: AppConfig,
    pub(crate) store: CoreStore,
}

impl PanelFixture {
    /// Build one group of 60 live sessions, 40 still connecting or failing.
    pub(crate) fn connecting_fleet() -> Self {
        let mut fixture = Self::new(60, 0, 0, 0, 0);
        for id in 21..=60 {
            let status = if id % 2 == 0 {
                ConnStatus::Connecting
            } else {
                ConnStatus::Failed("connection timed out".into())
            };
            fixture
                .store
                .core_mut(id)
                .unwrap()
                .apply(FeedMsg::Status(status));
        }
        fixture
    }

    /// Build the roster from the same configured identities that populate the store.
    pub(crate) fn new(
        cores: usize,
        strategies: usize,
        orders: usize,
        assets: usize,
        detects: usize,
    ) -> Self {
        let config = app_config_with_groups(cores, |_| unit_name(0));
        let sessions = config
            .servers
            .iter()
            .map(|server| SessionInput {
                id: server.id,
                name: server.name.clone(),
                group: server.group.clone(),
            })
            .collect();
        Self {
            sessions,
            config,
            store: core_store(cores, strategies, orders, assets, detects),
        }
    }
}

/// Run `body` in a process of its own whose data directory is a throwaway one.
///
/// The directory is chosen once per process and other tests read it, so the test runs itself again
/// as a child and `body` runs only there.
///
/// Args:
///     test: Full path of the calling test: `concat!(module_path!(), "::", "its_name")`.
///     body: The test itself.
pub(crate) fn in_own_data_dir(test: &str, body: impl FnOnce()) {
    in_own_data_dir_with(test, |root| {
        assert!(moon_core::config::paths::set_data_dir_override(root));
        body();
    });
}

/// Run the child hook before selecting a root so a generated fixture can install its own.
pub(crate) fn in_own_data_dir_with(test: &str, child: impl FnOnce(std::path::PathBuf)) {
    const ROOT: &str = "MOON_TEST_DATA_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        return child(root.into());
    }
    let test = test.split_once("::").expect("a path inside the crate").1;
    let root = std::env::temp_dir().join(format!(
        "moonterminal-test-{}-{}",
        std::process::id(),
        test.replace("::", "-")
    ));
    std::fs::create_dir_all(&root).expect("create the data directory");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--nocapture"])
        .env(ROOT, &root)
        .output()
        .expect("run the test in its own process");
    let _ = std::fs::remove_dir_all(&root);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed; 0 failed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The real application state over no configured cores, with no network and no loop that would save
/// it. It opens databases in the data directory, so it is built only inside [`in_own_data_dir`].
pub(crate) fn backend(
    chart_specs: Vec<crate::persistence::chart_persist::ChartTabSpec>,
    cx: &mut gpui::App,
) -> gpui::Entity<crate::Backend> {
    backend_over(
        AppConfig::headless(Vec::new()),
        chart_specs,
        Default::default(),
        cx,
    )
}

/// The same over live sessions of `cores` synthetic cores, which open no connection. Nothing drains
/// their feed, so none of them names an exchange or a price.
pub(crate) fn backend_with_cores(cores: usize, cx: &mut gpui::App) -> gpui::Entity<crate::Backend> {
    backend_with_presets(cores, Default::default(), cx)
}

/// Hand the loaded journal to the production constructor before the first window can open.
pub(crate) fn backend_with_presets(
    cores: usize,
    presets: moon_core::config::presets::PresetState,
    cx: &mut gpui::App,
) -> gpui::Entity<crate::Backend> {
    backend_over(app_config(cores), Vec::new(), presets, cx)
}

/// Install fixture names before constructing sessions, with connections always disabled.
pub(crate) fn synthetic_backend(
    cfg: AppConfig,
    cx: &mut gpui::App,
) -> gpui::Entity<crate::Backend> {
    backend_over(cfg, Vec::new(), Default::default(), cx)
}

/// Start only synthetic sessions, including when a fixture supplies a saved preset journal.
fn backend_over(
    mut cfg: AppConfig,
    chart_specs: Vec<crate::persistence::chart_persist::ChartTabSpec>,
    presets: moon_core::config::presets::PresetState,
    cx: &mut gpui::App,
) -> gpui::Entity<crate::Backend> {
    assert!(
        moon_core::config::paths::has_data_dir_override(),
        "the state must not open the databases of an installed terminal"
    );
    for server in &mut cfg.servers {
        server.synthetic = true;
    }
    let parts = crate::startup::boot::BackendParts {
        cfg,
        layout: Default::default(),
        layout_dirty: false,
        epoch: 0.0,
        persistence: std::rc::Rc::new(std::cell::RefCell::new(
            crate::persistence::coordinator::PersistenceCoordinator::start(),
        )),
        reports: None,
        valuation: None,
        crowd_live: false,
        detects_view: Default::default(),
        presets,
        presets_dirty: false,
        presets_writable: false,
        dock_states: Default::default(),
        auto_dock_startup: crate::persistence::auto_dock_persist::AutoDockStartupState {
            topology: None,
            automatic_persistence_allowed: false,
        },
        firetest: None,
        detached: Vec::new(),
        chart_specs,
        figures: Default::default(),
    };
    crate::startup::boot::new_backend(parts, cx).0
}

/// Run a visual benchmark with room for GPUI draw and cold localization on Windows.
pub(crate) fn on_visual_stack(work: impl FnOnce() + Send + 'static) {
    if let Err(panic) = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(work)
        .expect("start visual benchmark thread")
        .join()
    {
        std::panic::resume_unwind(panic);
    }
}

/// Exercise real UI event handlers on synthetic cores in an isolated profile.
pub(crate) fn with_visual_backend(
    test: &str,
    cores: usize,
    check: impl FnOnce(gpui::Entity<crate::Backend>, &mut gpui::App) + Send + 'static,
) {
    in_own_data_dir(test, || {
        on_visual_stack(move || {
            let app = visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| backend_with_cores(cores, cx));
            app.update(|cx| check(backend, cx));
            app.run_until_parked();
            app.quit();
        });
    });
}

/// Create a headless app with the normal presentation theme installed.
pub(crate) fn visual_app() -> gpui::TestAppContext {
    crate::test_locale::warm();
    let cx = gpui::TestAppContext::single();
    cx.update(|cx| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Dark,
                1.0,
            ),
            cx,
        );
    });
    cx
}

/// Put a real popup owner through the same edit signal and delayed focus
/// delivery as the terminal. Check the draft after any scheduled write was due.
pub(crate) fn edit_popup<T: 'static>(
    test: &str,
    open: fn(&gpui::Entity<crate::Backend>, &mut gpui::Window, &mut gpui::App) -> T,
    check: fn(T, &mut gpui::Window, &mut gpui::App),
) {
    use crate::shell::editor::gate;
    in_own_data_dir(test, || {
        on_visual_stack(move || {
            let mut app = visual_app();
            app.update(moon_ui::init);
            let backend = app.update(|cx| backend_with_cores(1, cx));
            let handle = app.open_window(gpui::size(gpui::px(920.), gpui::px(680.)), |_, _| {
                gpui::Empty
            });
            let owner = gpui::AnyWindowHandle::from(handle);
            let popup = owner
                .update(&mut app, |_, w, cx| open(&backend, w, cx))
                .unwrap();
            let layout = backend.read_with(&app, |b, _| serde_json::to_value(&b.layout).unwrap());
            owner
                .update(&mut app, |_, w, cx| gate::begin(&backend, w, cx, None))
                .unwrap();
            app.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            app.run_until_parked();
            owner
                .update(&mut app, |_, w, cx| {
                    check(popup, w, cx);
                    gate::end(&backend, w, cx);
                })
                .unwrap();
            app.run_until_parked();
            assert_eq!(
                layout,
                backend.read_with(&app, |b, _| serde_json::to_value(&b.layout).unwrap())
            );
        })
    });
}

/// A directory per warning test keeps the SQLite file and any WAL or SHM sidecars
/// under one guard. Bind the guard before opening a connection so it drops last.
pub(crate) fn warning_database() -> (impl Drop, std::path::PathBuf) {
    struct Guard(std::path::PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("moon-warning-{}-{n}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("warnings.sqlite");
    (Guard(dir), path)
}

#[cfg(test)]
mod tests;
